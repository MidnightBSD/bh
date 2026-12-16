use anyhow::{anyhow, Context, Result};
use flate2::{Decompress, FlushDecompress};
use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

const ENCODING_RAW: i32 = 0;
const ENCODING_COPYRECT: i32 = 1;
const ENCODING_ZLIB: i32 = 6;
const ENCODING_DESKTOP_SIZE: i32 = -223;
const ENCODING_EXTENDED_DESKTOP_SIZE: i32 = -308;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VncStatus {
    Disconnected,
    Connecting,
    Connected,
    Error(String),
}

impl VncStatus {
    pub fn label(&self) -> String {
        match self {
            VncStatus::Disconnected => "Disconnected".to_string(),
            VncStatus::Connecting => "Connecting to VM display...".to_string(),
            VncStatus::Connected => "Connected".to_string(),
            VncStatus::Error(e) => format!("Display: {e}"),
        }
    }
}

#[derive(Debug, Clone)]
pub enum VncInput {
    Key { down: bool, keysym: u32 },
    Pointer { x: u16, y: u16, button_mask: u8 },
    KeyCombo(Vec<u32>),
    ForceRefresh,
}

pub struct Framebuffer {
    pub width: u32,
    pub height: u32,
    /// BGRA (B8G8R8X8) pixels, matching Cairo Rgb24 on little-endian x86_64.
    pub pixels: Vec<u8>,
    pub generation: u64,
    pub status: VncStatus,
    pub desktop_name: String,
}

impl Framebuffer {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            pixels: Vec::new(),
            generation: 0,
            status: VncStatus::Disconnected,
            desktop_name: String::new(),
        }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        self.width = w;
        self.height = h;
        self.pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn blit_bgra(&mut self, x: u32, y: u32, w: u32, h: u32, src: &[u8]) {
        if self.width == 0 || self.height == 0 || w == 0 || h == 0 {
            return;
        }
        let fb_w = self.width as usize;
        let fb_h = self.height as usize;
        let x0 = x as usize;
        let y0 = y as usize;
        let rect_w = w as usize;
        let rect_h = h as usize;
        let row_bytes = rect_w * 4;

        for row in 0..rect_h {
            let dst_y = y0 + row;
            if dst_y >= fb_h {
                break;
            }
            let copy_w = rect_w.min(fb_w.saturating_sub(x0));
            if copy_w == 0 {
                continue;
            }
            let src_start = row * row_bytes;
            let src_end = src_start + copy_w * 4;
            if src_end > src.len() {
                break;
            }
            let dst_start = (dst_y * fb_w + x0) * 4;
            let dst_end = dst_start + copy_w * 4;
            self.pixels[dst_start..dst_end].copy_from_slice(&src[src_start..src_end]);
        }
    }

    pub fn copy_rect(&mut self, src_x: u32, src_y: u32, dst_x: u32, dst_y: u32, w: u32, h: u32) {
        if self.width == 0 || self.height == 0 || w == 0 || h == 0 {
            return;
        }
        let fb_w = self.width as usize;
        let fb_h = self.height as usize;
        let rw = w as usize;
        let rh = h as usize;
        let mut tmp = vec![0u8; rw * rh * 4];
        for row in 0..rh {
            let sy = src_y as usize + row;
            if sy >= fb_h {
                break;
            }
            let copy_w = rw.min(fb_w.saturating_sub(src_x as usize));
            let s0 = (sy * fb_w + src_x as usize) * 4;
            let d0 = row * rw * 4;
            tmp[d0..d0 + copy_w * 4].copy_from_slice(&self.pixels[s0..s0 + copy_w * 4]);
        }
        self.blit_bgra(dst_x, dst_y, w, h, &tmp);
    }

    pub fn save_png(&self, path: &Path) -> Result<()> {
        if self.width == 0 || self.height == 0 || self.pixels.is_empty() {
            return Err(anyhow!("No framebuffer image available yet"));
        }
        let file = File::create(path)
            .with_context(|| format!("Failed to create screenshot {}", path.display()))?;
        let w = BufWriter::new(file);
        let mut encoder = png::Encoder::new(w, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;

        let mut rgb = Vec::with_capacity((self.width * self.height * 3) as usize);
        for px in self.pixels.chunks_exact(4) {
            // BGRA -> RGB
            rgb.push(px[2]);
            rgb.push(px[1]);
            rgb.push(px[0]);
        }
        writer.write_image_data(&rgb)?;
        Ok(())
    }
}

pub struct VncSession {
    framebuffer: Arc<Mutex<Framebuffer>>,
    input_tx: Arc<Mutex<Option<mpsc::Sender<VncInput>>>>,
    stop_flag: Arc<AtomicBool>,
}

impl VncSession {
    /// Start a background VNC/RFB client session that automatically connects and
    /// reconnects until `disconnect()` is called.
    pub fn connect(endpoint: String) -> Arc<Self> {
        let framebuffer = Arc::new(Mutex::new(Framebuffer::new()));
        let input_tx: Arc<Mutex<Option<mpsc::Sender<VncInput>>>> = Arc::new(Mutex::new(None));
        let stop_flag = Arc::new(AtomicBool::new(false));

        let session = Arc::new(Self {
            framebuffer: Arc::clone(&framebuffer),
            input_tx: Arc::clone(&input_tx),
            stop_flag: Arc::clone(&stop_flag),
        });

        thread::spawn(move || {
            run_session_loop(endpoint, framebuffer, input_tx, stop_flag);
        });

        session
    }

    pub fn framebuffer(&self) -> &Arc<Mutex<Framebuffer>> {
        &self.framebuffer
    }

    pub fn send_input(&self, input: VncInput) {
        if let Some(tx) = self.input_tx.lock().unwrap().as_ref() {
            let _ = tx.send(input);
        }
    }

    pub fn disconnect(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.input_tx.lock().unwrap().take();
        let mut fb = self.framebuffer.lock().unwrap();
        fb.status = VncStatus::Disconnected;
        fb.generation = fb.generation.wrapping_add(1);
    }

    pub fn save_screenshot(&self, path: &Path) -> Result<()> {
        let fb = self.framebuffer.lock().unwrap();
        fb.save_png(path)
    }
}

impl Drop for VncSession {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

fn run_session_loop(
    endpoint: String,
    fb: Arc<Mutex<Framebuffer>>,
    input_tx_slot: Arc<Mutex<Option<mpsc::Sender<VncInput>>>>,
    stop_flag: Arc<AtomicBool>,
) {
    while !stop_flag.load(Ordering::SeqCst) {
        set_status(&fb, VncStatus::Connecting);

        let sock_addr = match resolve_endpoint(&endpoint) {
            Ok(a) => a,
            Err(err) => {
                set_status(&fb, VncStatus::Error(err.to_string()));
                sleep_interruptible(&stop_flag, 600);
                continue;
            }
        };

        let stream = match TcpStream::connect_timeout(&sock_addr, Duration::from_millis(800)) {
            Ok(s) => s,
            Err(_) => {
                // VM may still be initializing UEFI GOP; retry quietly.
                sleep_interruptible(&stop_flag, 350);
                continue;
            }
        };

        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

        if let Err(err) = run_rfb_connection(stream, &fb, &input_tx_slot, &stop_flag) {
            if !stop_flag.load(Ordering::SeqCst) {
                set_status(&fb, VncStatus::Error(err.to_string()));
            }
        }

        input_tx_slot.lock().unwrap().take();
        if !stop_flag.load(Ordering::SeqCst) {
            sleep_interruptible(&stop_flag, 400);
        }
    }

    set_status(&fb, VncStatus::Disconnected);
}

fn resolve_endpoint(endpoint: &str) -> Result<SocketAddr> {
    endpoint
        .to_socket_addrs()
        .with_context(|| format!("Invalid VNC address '{endpoint}'"))?
        .next()
        .ok_or_else(|| anyhow!("Could not resolve VNC address '{endpoint}'"))
}

fn sleep_interruptible(stop: &AtomicBool, total_ms: u64) {
    let mut elapsed = 0;
    while elapsed < total_ms && !stop.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(50));
        elapsed += 50;
    }
}

fn set_status(fb: &Arc<Mutex<Framebuffer>>, status: VncStatus) {
    let mut guard = fb.lock().unwrap();
    if guard.status != status {
        guard.status = status;
        guard.generation = guard.generation.wrapping_add(1);
    }
}

fn read_exact_interruptible(
    stream: &mut TcpStream,
    buf: &mut [u8],
    stop: &AtomicBool,
) -> Result<()> {
    let mut offset = 0;
    while offset < buf.len() {
        if stop.load(Ordering::SeqCst) {
            return Err(anyhow!("Disconnected"));
        }
        match stream.read(&mut buf[offset..]) {
            Ok(0) => return Err(anyhow!("VNC server closed connection")),
            Ok(n) => offset += n,
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut
                    || e.kind() == std::io::ErrorKind::Interrupted =>
            {
                continue;
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn run_rfb_connection(
    mut stream: TcpStream,
    fb: &Arc<Mutex<Framebuffer>>,
    input_tx_slot: &Arc<Mutex<Option<mpsc::Sender<VncInput>>>>,
    stop: &AtomicBool,
) -> Result<()> {
    // 1. ProtocolVersion handshake
    let mut ver_buf = [0u8; 12];
    read_exact_interruptible(&mut stream, &mut ver_buf, stop)?;
    let server_ver = String::from_utf8_lossy(&ver_buf);
    if !server_ver.starts_with("RFB ") {
        return Err(anyhow!("Invalid RFB greeting: {}", server_ver.trim()));
    }
    let use_38 = !server_ver.starts_with("RFB 003.003");
    if use_38 {
        stream.write_all(b"RFB 003.008\n")?;
    } else {
        stream.write_all(b"RFB 003.003\n")?;
    }
    stream.flush()?;

    // 2. Security handshake
    if use_38 {
        let mut count_buf = [0u8; 1];
        read_exact_interruptible(&mut stream, &mut count_buf, stop)?;
        let count = count_buf[0] as usize;
        if count == 0 {
            let reason = read_rfb_string(&mut stream, stop)?;
            return Err(anyhow!("VNC handshake rejected: {reason}"));
        }
        let mut types = vec![0u8; count];
        read_exact_interruptible(&mut stream, &mut types, stop)?;
        if !types.contains(&1) {
            return Err(anyhow!(
                "VNC server requires unsupported authentication (types: {types:?})"
            ));
        }
        // Choose SecurityType::None (1)
        stream.write_all(&[1u8])?;
        stream.flush()?;

        let mut sec_res = [0u8; 4];
        read_exact_interruptible(&mut stream, &mut sec_res, stop)?;
        let res_code = u32::from_be_bytes(sec_res);
        if res_code != 0 {
            let reason = read_rfb_string(&mut stream, stop).unwrap_or_default();
            return Err(anyhow!("VNC security failed ({res_code}): {reason}"));
        }
    } else {
        let mut sec_type = [0u8; 4];
        read_exact_interruptible(&mut stream, &mut sec_type, stop)?;
        let st = u32::from_be_bytes(sec_type);
        if st != 1 {
            return Err(anyhow!("Unsupported RFB 3.3 security type: {st}"));
        }
    }

    // 3. ClientInit (shared = 1)
    stream.write_all(&[1u8])?;
    stream.flush()?;

    // 4. ServerInit
    let mut init_hdr = [0u8; 24];
    read_exact_interruptible(&mut stream, &mut init_hdr, stop)?;
    let mut fb_w = u16::from_be_bytes([init_hdr[0], init_hdr[1]]);
    let mut fb_h = u16::from_be_bytes([init_hdr[2], init_hdr[3]]);
    let name_len = u32::from_be_bytes([init_hdr[20], init_hdr[21], init_hdr[22], init_hdr[23]]);
    let mut name_bytes = vec![0u8; (name_len as usize).min(4096)];
    if !name_bytes.is_empty() {
        read_exact_interruptible(&mut stream, &mut name_bytes, stop)?;
    }
    let desktop_name = String::from_utf8_lossy(&name_bytes).to_string();

    {
        let mut guard = fb.lock().unwrap();
        guard.desktop_name = desktop_name;
        guard.resize(fb_w as u32, fb_h as u32);
        guard.status = VncStatus::Connected;
    }

    // 5. Send SetPixelFormat (32-bit little-endian BGRX -> matches Cairo Rgb24)
    let mut spf = [0u8; 20];
    spf[0] = 0; // SetPixelFormat
    spf[4] = 32; // bits-per-pixel
    spf[5] = 24; // depth
    spf[6] = 0; // big-endian = false
    spf[7] = 1; // true-colour = true
    spf[8..10].copy_from_slice(&255u16.to_be_bytes()); // red-max
    spf[10..12].copy_from_slice(&255u16.to_be_bytes()); // green-max
    spf[12..14].copy_from_slice(&255u16.to_be_bytes()); // blue-max
    spf[14] = 16; // red-shift
    spf[15] = 8; // green-shift
    spf[16] = 0; // blue-shift
    stream.write_all(&spf)?;

    // 6. Send SetEncodings
    let encodings: [i32; 5] = [
        ENCODING_ZLIB,
        ENCODING_COPYRECT,
        ENCODING_RAW,
        ENCODING_DESKTOP_SIZE,
        ENCODING_EXTENDED_DESKTOP_SIZE,
    ];
    let mut enc_msg = Vec::with_capacity(4 + encodings.len() * 4);
    enc_msg.push(2); // SetEncodings
    enc_msg.push(0);
    enc_msg.extend_from_slice(&(encodings.len() as u16).to_be_bytes());
    for enc in encodings {
        enc_msg.extend_from_slice(&enc.to_be_bytes());
    }
    stream.write_all(&enc_msg)?;
    stream.flush()?;

    // Spawn dedicated writer thread for non-blocking keyboard/mouse/update requests
    let mut write_stream = stream.try_clone()?;
    let (tx, rx) = mpsc::channel::<VncInput>();
    let (fbur_tx, fbur_rx) = mpsc::channel::<(bool, u16, u16)>();
    *input_tx_slot.lock().unwrap() = Some(tx);

    // Send initial full framebuffer update request
    let _ = fbur_tx.send((false, fb_w, fb_h));

    let writer_stop = Arc::new(AtomicBool::new(false));
    let writer_stop_clone = Arc::clone(&writer_stop);
    let fb_dims = Arc::new(Mutex::new((fb_w, fb_h)));
    let fb_dims_writer = Arc::clone(&fb_dims);

    let writer_thread = thread::spawn(move || {
        while !writer_stop_clone.load(Ordering::SeqCst) {
            let mut did_work = false;
            while let Ok((incremental, w, h)) = fbur_rx.try_recv() {
                did_work = true;
                let mut req = [0u8; 10];
                req[0] = 3; // FramebufferUpdateRequest
                req[1] = if incremental { 1 } else { 0 };
                req[2..4].copy_from_slice(&0u16.to_be_bytes());
                req[4..6].copy_from_slice(&0u16.to_be_bytes());
                req[6..8].copy_from_slice(&w.to_be_bytes());
                req[8..10].copy_from_slice(&h.to_be_bytes());
                if write_stream.write_all(&req).is_err() {
                    return;
                }
            }
            while let Ok(input) = rx.try_recv() {
                did_work = true;
                let res = match input {
                    VncInput::Key { down, keysym } => write_key_event(&mut write_stream, down, keysym),
                    VncInput::Pointer { x, y, button_mask } => {
                        let mut msg = [0u8; 6];
                        msg[0] = 5; // PointerEvent
                        msg[1] = button_mask;
                        msg[2..4].copy_from_slice(&x.to_be_bytes());
                        msg[4..6].copy_from_slice(&y.to_be_bytes());
                        write_stream.write_all(&msg)
                    }
                    VncInput::KeyCombo(keys) => {
                        let mut r = Ok(());
                        for &k in &keys {
                            r = write_key_event(&mut write_stream, true, k);
                            if r.is_err() {
                                break;
                            }
                        }
                        let _ = write_stream.flush();
                        thread::sleep(Duration::from_millis(45));
                        if r.is_ok() {
                            for &k in keys.iter().rev() {
                                r = write_key_event(&mut write_stream, false, k);
                                if r.is_err() {
                                    break;
                                }
                            }
                        }
                        r
                    }
                    VncInput::ForceRefresh => {
                        let (w, h) = *fb_dims_writer.lock().unwrap();
                        let mut req = [0u8; 10];
                        req[0] = 3;
                        req[1] = 0;
                        req[6..8].copy_from_slice(&w.to_be_bytes());
                        req[8..10].copy_from_slice(&h.to_be_bytes());
                        write_stream.write_all(&req)
                    }
                };
                if res.is_err() {
                    return;
                }
            }
            if did_work {
                if write_stream.flush().is_err() {
                    return;
                }
            } else {
                thread::sleep(Duration::from_millis(8));
            }
        }
    });

    // 7. Main RFB read loop
    let mut zlib = Decompress::new(true);
    let mut raw_buf: Vec<u8> = Vec::new();
    let mut comp_buf: Vec<u8> = Vec::new();

    let loop_result = (|| -> Result<()> {
        while !stop.load(Ordering::SeqCst) {
            let mut msg_type = [0u8; 1];
            read_exact_interruptible(&mut stream, &mut msg_type, stop)?;

            match msg_type[0] {
                0 => {
                    // FramebufferUpdate
                    let mut hdr = [0u8; 3];
                    read_exact_interruptible(&mut stream, &mut hdr, stop)?;
                    let num_rects = u16::from_be_bytes([hdr[1], hdr[2]]);
                    let mut resized = false;
                    let mut updated = false;

                    for _ in 0..num_rects {
                        let mut rhdr = [0u8; 12];
                        read_exact_interruptible(&mut stream, &mut rhdr, stop)?;
                        let rx = u16::from_be_bytes([rhdr[0], rhdr[1]]);
                        let ry = u16::from_be_bytes([rhdr[2], rhdr[3]]);
                        let rw = u16::from_be_bytes([rhdr[4], rhdr[5]]);
                        let rh = u16::from_be_bytes([rhdr[6], rhdr[7]]);
                        let encoding =
                            i32::from_be_bytes([rhdr[8], rhdr[9], rhdr[10], rhdr[11]]);

                        match encoding {
                            ENCODING_RAW => {
                                let needed = (rw as usize) * (rh as usize) * 4;
                                raw_buf.resize(needed, 0);
                                read_exact_interruptible(&mut stream, &mut raw_buf, stop)?;
                                let mut guard = fb.lock().unwrap();
                                guard.blit_bgra(rx as u32, ry as u32, rw as u32, rh as u32, &raw_buf);
                                updated = true;
                            }
                            ENCODING_ZLIB => {
                                let mut len_buf = [0u8; 4];
                                read_exact_interruptible(&mut stream, &mut len_buf, stop)?;
                                let comp_len = u32::from_be_bytes(len_buf) as usize;
                                comp_buf.resize(comp_len, 0);
                                read_exact_interruptible(&mut stream, &mut comp_buf, stop)?;

                                let expected = (rw as usize) * (rh as usize) * 4;
                                raw_buf.resize(expected, 0);
                                decompress_exact(&mut zlib, &comp_buf, &mut raw_buf)?;

                                let mut guard = fb.lock().unwrap();
                                guard.blit_bgra(rx as u32, ry as u32, rw as u32, rh as u32, &raw_buf);
                                updated = true;
                            }
                            ENCODING_COPYRECT => {
                                let mut src_xy = [0u8; 4];
                                read_exact_interruptible(&mut stream, &mut src_xy, stop)?;
                                let sx = u16::from_be_bytes([src_xy[0], src_xy[1]]);
                                let sy = u16::from_be_bytes([src_xy[2], src_xy[3]]);
                                let mut guard = fb.lock().unwrap();
                                guard.copy_rect(
                                    sx as u32, sy as u32, rx as u32, ry as u32, rw as u32, rh as u32,
                                );
                                updated = true;
                            }
                            ENCODING_DESKTOP_SIZE => {
                                fb_w = rw;
                                fb_h = rh;
                                *fb_dims.lock().unwrap() = (fb_w, fb_h);
                                let mut guard = fb.lock().unwrap();
                                guard.resize(fb_w as u32, fb_h as u32);
                                resized = true;
                            }
                            ENCODING_EXTENDED_DESKTOP_SIZE => {
                                let mut ext_hdr = [0u8; 4];
                                read_exact_interruptible(&mut stream, &mut ext_hdr, stop)?;
                                let num_screens = ext_hdr[0] as usize;
                                let mut skip = vec![0u8; num_screens * 16];
                                if !skip.is_empty() {
                                    read_exact_interruptible(&mut stream, &mut skip, stop)?;
                                }
                                fb_w = rw;
                                fb_h = rh;
                                *fb_dims.lock().unwrap() = (fb_w, fb_h);
                                let mut guard = fb.lock().unwrap();
                                guard.resize(fb_w as u32, fb_h as u32);
                                resized = true;
                            }
                            other => {
                                return Err(anyhow!("Unsupported VNC encoding {other}"));
                            }
                        }
                    }

                    if updated {
                        let mut guard = fb.lock().unwrap();
                        guard.generation = guard.generation.wrapping_add(1);
                    }

                    // Request next frame (full refresh on resize, incremental otherwise)
                    let _ = fbur_tx.send((!resized, fb_w, fb_h));
                }
                1 => {
                    // SetColourMapEntries
                    let mut hdr = [0u8; 5];
                    read_exact_interruptible(&mut stream, &mut hdr, stop)?;
                    let num_colors = u16::from_be_bytes([hdr[3], hdr[4]]) as usize;
                    let mut skip = vec![0u8; num_colors * 6];
                    read_exact_interruptible(&mut stream, &mut skip, stop)?;
                }
                2 => {
                    // Bell - ignore
                }
                3 => {
                    // ServerCutText
                    let mut hdr = [0u8; 7];
                    read_exact_interruptible(&mut stream, &mut hdr, stop)?;
                    let len = u32::from_be_bytes([hdr[3], hdr[4], hdr[5], hdr[6]]) as usize;
                    let mut skip = vec![0u8; len];
                    if len > 0 {
                        read_exact_interruptible(&mut stream, &mut skip, stop)?;
                    }
                }
                other => {
                    return Err(anyhow!("Unknown RFB server message type {other}"));
                }
            }
        }
        Ok(())
    })();

    writer_stop.store(true, Ordering::SeqCst);
    let _ = writer_thread.join();
    loop_result
}

fn write_key_event(stream: &mut TcpStream, down: bool, keysym: u32) -> std::io::Result<()> {
    let mut msg = [0u8; 8];
    msg[0] = 4; // KeyEvent
    msg[1] = if down { 1 } else { 0 };
    msg[4..8].copy_from_slice(&keysym.to_be_bytes());
    stream.write_all(&msg)
}

fn read_rfb_string(stream: &mut TcpStream, stop: &AtomicBool) -> Result<String> {
    let mut len_buf = [0u8; 4];
    read_exact_interruptible(stream, &mut len_buf, stop)?;
    let len = (u32::from_be_bytes(len_buf) as usize).min(4096);
    let mut buf = vec![0u8; len];
    if len > 0 {
        read_exact_interruptible(stream, &mut buf, stop)?;
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

fn decompress_exact(zlib: &mut Decompress, input: &[u8], output: &mut [u8]) -> Result<()> {
    let mut in_pos = 0;
    let mut out_pos = 0;
    while out_pos < output.len() {
        let before_in = zlib.total_in();
        let before_out = zlib.total_out();
        zlib.decompress(&input[in_pos..], &mut output[out_pos..], FlushDecompress::Sync)
            .context("RFB Zlib decompression failed")?;
        let consumed = (zlib.total_in() - before_in) as usize;
        let produced = (zlib.total_out() - before_out) as usize;
        in_pos += consumed;
        out_pos += produced;
        if consumed == 0 && produced == 0 {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn test_rfb_client_handshake_raw_update_and_png() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server_thread = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // ProtocolVersion 3.8
            s.write_all(b"RFB 003.008\n").unwrap();
            let mut client_ver = [0u8; 12];
            s.read_exact(&mut client_ver).unwrap();
            assert_eq!(&client_ver, b"RFB 003.008\n");

            // Security: 1 type = None (1)
            s.write_all(&[1, 1]).unwrap();
            let mut chosen = [0u8; 1];
            s.read_exact(&mut chosen).unwrap();
            assert_eq!(chosen[0], 1);
            // SecurityResult = OK (0)
            s.write_all(&0u32.to_be_bytes()).unwrap();

            // ClientInit
            let mut shared = [0u8; 1];
            s.read_exact(&mut shared).unwrap();

            // ServerInit: 4x2 framebuffer, desktop name "test"
            let mut init = vec![0u8; 24];
            init[0..2].copy_from_slice(&4u16.to_be_bytes());
            init[2..4].copy_from_slice(&2u16.to_be_bytes());
            init[20..24].copy_from_slice(&4u32.to_be_bytes());
            init.extend_from_slice(b"test");
            s.write_all(&init).unwrap();

            // Drain SetPixelFormat (20 bytes) + SetEncodings (4 + 5*4 = 24 bytes) + FBUR (10 bytes)
            let mut hdr = [0u8; 54];
            s.read_exact(&mut hdr).unwrap();

            // Send 1 Raw rectangle covering 4x2 pixels (BGRA: Blue=0x10, Green=0x20, Red=0x30, X=0)
            let mut update = Vec::new();
            update.push(0); // FramebufferUpdate
            update.push(0);
            update.extend_from_slice(&1u16.to_be_bytes()); // 1 rect
            update.extend_from_slice(&0u16.to_be_bytes()); // x
            update.extend_from_slice(&0u16.to_be_bytes()); // y
            update.extend_from_slice(&4u16.to_be_bytes()); // w
            update.extend_from_slice(&2u16.to_be_bytes()); // h
            update.extend_from_slice(&ENCODING_RAW.to_be_bytes());
            for _ in 0..8 {
                update.extend_from_slice(&[0x10, 0x20, 0x30, 0x00]);
            }
            s.write_all(&update).unwrap();
            s.flush().unwrap();

            thread::sleep(Duration::from_millis(300));
        });

        let session = VncSession::connect(addr.to_string());
        let mut got_pixels = false;
        for _ in 0..40 {
            {
                let fb = session.framebuffer().lock().unwrap();
                if fb.width == 4 && fb.height == 2 && fb.pixels.len() == 32 && fb.pixels[0] == 0x10 {
                    assert_eq!(&fb.pixels[0..4], &[0x10, 0x20, 0x30, 0x00]);
                    got_pixels = true;
                    break;
                }
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(got_pixels, "VNC client did not receive expected framebuffer pixels");

        let png_path = std::env::temp_dir().join("bh-vnc-test.png");
        session.save_screenshot(&png_path).unwrap();
        assert!(png_path.exists());
        let _ = std::fs::remove_file(&png_path);

        session.disconnect();
        let _ = server_thread.join();
    }
}
