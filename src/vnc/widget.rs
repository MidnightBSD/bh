use crate::vnc::client::{VncInput, VncSession, VncStatus};
use gtk4::cairo;
use gtk4::glib;
use gtk4::glib::translate::IntoGlib;
use gtk4::prelude::*;
use gtk4::{DrawingArea, EventControllerKey, EventControllerMotion, EventControllerScroll, EventControllerScrollFlags, GestureClick};
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Default)]
struct ViewportRect {
    offset_x: f64,
    offset_y: f64,
    draw_w: f64,
    draw_h: f64,
    fb_w: u32,
    fb_h: u32,
}

#[derive(Clone)]
pub struct VncDisplayWidget {
    drawing_area: DrawingArea,
    session: Rc<RefCell<Option<Arc<VncSession>>>>,
    scale_to_fit: Rc<Cell<bool>>,
    button_mask: Rc<Cell<u8>>,
    last_gen: Rc<Cell<u64>>,
    status_cb: Rc<RefCell<Option<Box<dyn Fn(VncStatus, u32, u32)>>>>,
}

impl VncDisplayWidget {
    pub fn new() -> Self {
        let drawing_area = DrawingArea::new();
        drawing_area.set_hexpand(true);
        drawing_area.set_vexpand(true);
        drawing_area.set_focusable(true);
        drawing_area.set_can_focus(true);
        drawing_area.add_css_class("vm-canvas");

        let session: Rc<RefCell<Option<Arc<VncSession>>>> = Rc::new(RefCell::new(None));
        let scale_to_fit = Rc::new(Cell::new(true));
        let viewport = Rc::new(Cell::new(ViewportRect::default()));
        let button_mask = Rc::new(Cell::new(0u8));
        let last_pos = Rc::new(Cell::new((0u16, 0u16)));
        let last_gen = Rc::new(Cell::new(u64::MAX));
        let status_cb: Rc<RefCell<Option<Box<dyn Fn(VncStatus, u32, u32)>>>> =
            Rc::new(RefCell::new(None));

        // Draw callback
        {
            let session_c = Rc::clone(&session);
            let scale_c = Rc::clone(&scale_to_fit);
            let viewport_c = Rc::clone(&viewport);
            drawing_area.set_draw_func(move |_area, cr, width, height| {
                // Dark VirtualBox-like matte background
                cr.set_source_rgb(0.06, 0.07, 0.09);
                let _ = cr.paint();

                let sess_opt = session_c.borrow().clone();
                let Some(sess) = sess_opt else {
                    return;
                };

                let fb = sess.framebuffer().lock().unwrap();
                if fb.width == 0 || fb.height == 0 || fb.pixels.is_empty() {
                    // Draw centered status hint while connecting
                    cr.set_source_rgb(0.75, 0.78, 0.84);
                    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
                    cr.set_font_size(15.0);
                    let msg = fb.status.label();
                    if let Ok(ext) = cr.text_extents(&msg) {
                        let x = (width as f64 - ext.width()) * 0.5;
                        let y = (height as f64 + ext.height()) * 0.5;
                        cr.move_to(x, y);
                        let _ = cr.show_text(&msg);
                    }
                    return;
                }

                let fb_w = fb.width as i32;
                let fb_h = fb.height as i32;
                let stride = fb_w * 4;
                // Clone pixel slice into owned Vec for safe ImageSurface construction
                let pixels = fb.pixels.clone();
                drop(fb);

                let Ok(surface) = cairo::ImageSurface::create_for_data(
                    pixels,
                    cairo::Format::Rgb24,
                    fb_w,
                    fb_h,
                    stride,
                ) else {
                    return;
                };

                let area_w = width.max(1) as f64;
                let area_h = height.max(1) as f64;
                let src_w = fb_w as f64;
                let src_h = fb_h as f64;

                let (draw_w, draw_h, scale) = if scale_c.get() {
                    let s = (area_w / src_w).min(area_h / src_h).max(0.05);
                    (src_w * s, src_h * s, s)
                } else {
                    (src_w, src_h, 1.0)
                };

                let offset_x = ((area_w - draw_w) * 0.5).max(0.0);
                let offset_y = ((area_h - draw_h) * 0.5).max(0.0);

                viewport_c.set(ViewportRect {
                    offset_x,
                    offset_y,
                    draw_w,
                    draw_h,
                    fb_w: fb_w as u32,
                    fb_h: fb_h as u32,
                });

                let _ = cr.save();
                cr.translate(offset_x, offset_y);
                cr.scale(scale, scale);
                let _ = cr.set_source_surface(&surface, 0.0, 0.0);
                cr.source().set_filter(if (scale - 1.0).abs() < 0.001 {
                    cairo::Filter::Nearest
                } else {
                    cairo::Filter::Bilinear
                });
                let _ = cr.paint();
                let _ = cr.restore();
            });
        }

        // Keyboard controller
        {
            let key_ctrl = EventControllerKey::new();
            let sess_press = Rc::clone(&session);
            key_ctrl.connect_key_pressed(move |_ctrl, keyval, _keycode, _state| {
                if let Some(sess) = sess_press.borrow().as_ref() {
                    sess.send_input(VncInput::Key {
                        down: true,
                        keysym: keyval.into_glib(),
                    });
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });

            let sess_release = Rc::clone(&session);
            key_ctrl.connect_key_released(move |_ctrl, keyval, _keycode, _state| {
                if let Some(sess) = sess_release.borrow().as_ref() {
                    sess.send_input(VncInput::Key {
                        down: false,
                        keysym: keyval.into_glib(),
                    });
                }
            });

            drawing_area.add_controller(key_ctrl);
        }

        // Pointer motion controller
        {
            let motion = EventControllerMotion::new();
            let sess_c = Rc::clone(&session);
            let vp_c = Rc::clone(&viewport);
            let mask_c = Rc::clone(&button_mask);
            let pos_c = Rc::clone(&last_pos);
            motion.connect_motion(move |_ctrl, x, y| {
                if let Some((gx, gy)) = map_coords(vp_c.get(), x, y) {
                    pos_c.set((gx, gy));
                    if let Some(sess) = sess_c.borrow().as_ref() {
                        sess.send_input(VncInput::Pointer {
                            x: gx,
                            y: gy,
                            button_mask: mask_c.get(),
                        });
                    }
                }
            });
            drawing_area.add_controller(motion);
        }

        // Mouse button clicks (all buttons: 0)
        {
            let click = GestureClick::new();
            click.set_button(0);

            let area_p = drawing_area.clone();
            let sess_p = Rc::clone(&session);
            let vp_p = Rc::clone(&viewport);
            let mask_p = Rc::clone(&button_mask);
            let pos_p = Rc::clone(&last_pos);
            click.connect_pressed(move |gesture, _n, x, y| {
                area_p.grab_focus();
                let bit = gtk_button_to_rfb_bit(gesture.current_button());
                let new_mask = mask_p.get() | bit;
                mask_p.set(new_mask);
                if let Some((gx, gy)) = map_coords(vp_p.get(), x, y) {
                    pos_p.set((gx, gy));
                    if let Some(sess) = sess_p.borrow().as_ref() {
                        sess.send_input(VncInput::Pointer {
                            x: gx,
                            y: gy,
                            button_mask: new_mask,
                        });
                    }
                }
            });

            let sess_r = Rc::clone(&session);
            let vp_r = Rc::clone(&viewport);
            let mask_r = Rc::clone(&button_mask);
            let pos_r = Rc::clone(&last_pos);
            click.connect_released(move |gesture, _n, x, y| {
                let bit = gtk_button_to_rfb_bit(gesture.current_button());
                let new_mask = mask_r.get() & !bit;
                mask_r.set(new_mask);
                let (gx, gy) = map_coords(vp_r.get(), x, y).unwrap_or_else(|| pos_r.get());
                if let Some(sess) = sess_r.borrow().as_ref() {
                    sess.send_input(VncInput::Pointer {
                        x: gx,
                        y: gy,
                        button_mask: new_mask,
                    });
                }
            });

            drawing_area.add_controller(click);
        }

        // Mouse wheel scroll
        {
            let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
            let sess_s = Rc::clone(&session);
            let mask_s = Rc::clone(&button_mask);
            let pos_s = Rc::clone(&last_pos);
            scroll.connect_scroll(move |_ctrl, _dx, dy| {
                let bit = if dy < 0.0 {
                    1u8 << 3 // scroll up (button 4)
                } else if dy > 0.0 {
                    1u8 << 4 // scroll down (button 5)
                } else {
                    return glib::Propagation::Proceed;
                };
                if let Some(sess) = sess_s.borrow().as_ref() {
                    let (gx, gy) = pos_s.get();
                    let cur = mask_s.get();
                    sess.send_input(VncInput::Pointer {
                        x: gx,
                        y: gy,
                        button_mask: cur | bit,
                    });
                    sess.send_input(VncInput::Pointer {
                        x: gx,
                        y: gy,
                        button_mask: cur,
                    });
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            drawing_area.add_controller(scroll);
        }

        // Frame update poll (only redraws when framebuffer generation increments)
        {
            let area_weak = drawing_area.downgrade();
            let sess_c = Rc::clone(&session);
            let last_gen_c = Rc::clone(&last_gen);
            let status_cb_c = Rc::clone(&status_cb);
            let scale_c = Rc::clone(&scale_to_fit);

            glib::timeout_add_local(Duration::from_millis(20), move || {
                let Some(area) = area_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let sess_opt = sess_c.borrow().clone();
                if let Some(sess) = sess_opt {
                    let (gen, status, w, h) = {
                        let fb = sess.framebuffer().lock().unwrap();
                        (fb.generation, fb.status.clone(), fb.width, fb.height)
                    };
                    if gen != last_gen_c.get() {
                        last_gen_c.set(gen);
                        if !scale_c.get() && w > 0 && h > 0 {
                            area.set_content_width(w as i32);
                            area.set_content_height(h as i32);
                        } else {
                            area.set_content_width(0);
                            area.set_content_height(0);
                        }
                        area.queue_draw();
                        if let Some(cb) = status_cb_c.borrow().as_ref() {
                            cb(status, w, h);
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        Self {
            drawing_area,
            session,
            scale_to_fit,
            button_mask,
            last_gen,
            status_cb,
        }
    }

    pub fn widget(&self) -> &DrawingArea {
        &self.drawing_area
    }

    pub fn attach_session(&self, session: Option<Arc<VncSession>>) {
        *self.session.borrow_mut() = session;
        self.last_gen.set(u64::MAX);
        self.button_mask.set(0);
        self.drawing_area.queue_draw();
    }

    pub fn current_session(&self) -> Option<Arc<VncSession>> {
        self.session.borrow().clone()
    }

    pub fn set_scale_to_fit(&self, enabled: bool) {
        self.scale_to_fit.set(enabled);
        self.last_gen.set(u64::MAX);
        self.drawing_area.queue_draw();
    }

    pub fn on_status_changed<F: Fn(VncStatus, u32, u32) + 'static>(&self, cb: F) {
        *self.status_cb.borrow_mut() = Some(Box::new(cb));
    }

    pub fn send_key_combo(&self, keysyms: Vec<u32>) {
        if let Some(sess) = self.session.borrow().as_ref() {
            sess.send_input(VncInput::KeyCombo(keysyms));
        }
    }

    pub fn force_refresh(&self) {
        if let Some(sess) = self.session.borrow().as_ref() {
            sess.send_input(VncInput::ForceRefresh);
        }
    }

    pub fn save_screenshot(&self, path: &Path) -> anyhow::Result<()> {
        let sess = self
            .session
            .borrow()
            .clone()
            .ok_or_else(|| anyhow::anyhow!("No active VM display session"))?;
        sess.save_screenshot(path)
    }
}

fn gtk_button_to_rfb_bit(button: u32) -> u8 {
    match button {
        1 => 1 << 0, // Left
        2 => 1 << 1, // Middle
        3 => 1 << 2, // Right
        _ => 0,
    }
}

fn map_coords(vp: ViewportRect, widget_x: f64, widget_y: f64) -> Option<(u16, u16)> {
    if vp.fb_w == 0 || vp.fb_h == 0 || vp.draw_w <= 0.0 || vp.draw_h <= 0.0 {
        return None;
    }
    let nx = ((widget_x - vp.offset_x) / vp.draw_w).clamp(0.0, 1.0);
    let ny = ((widget_y - vp.offset_y) / vp.draw_h).clamp(0.0, 1.0);
    let gx = (nx * (vp.fb_w.saturating_sub(1)) as f64).round() as u16;
    let gy = (ny * (vp.fb_h.saturating_sub(1)) as f64).round() as u16;
    Some((gx, gy))
}

/// Common X11 keysyms for shortcut buttons (Ctrl+Alt+Del, TTY switches, Super).
pub mod keysyms {
    pub const CTRL_L: u32 = 0xffe3;
    pub const ALT_L: u32 = 0xffe9;
    pub const DELETE: u32 = 0xffff;
    pub const SUPER_L: u32 = 0xffeb;
    pub const F1: u32 = 0xffbe;
    pub const F2: u32 = 0xffbf;
    pub const F3: u32 = 0xffc0;
    pub const F4: u32 = 0xffc1;
}
