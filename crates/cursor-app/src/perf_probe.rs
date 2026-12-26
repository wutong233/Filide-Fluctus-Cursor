//! Headless, deterministic performance probe. No cursor replacement, hotkeys or visible windows.
use anyhow::Result;
use cursor_core::{Config, CursorKind, MotionStyle, ThemeVariant};
use cursor_platform_win::{overlay_win::OverlayWindow, timer::HighResTimerGuard};
use cursor_render::{CursorRenderer, FrameTransform, RigVectorRenderer};
use serde_json::{json, Value};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    size: u32,
    faults: u32,
    peak_ws: usize,
    ws: usize,
    peak_pool: usize,
    pool: usize,
    peak_nonpaged: usize,
    nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
    private: usize,
}

fn measure() -> (f64, usize, usize) {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn GetProcessTimes(
                p: isize,
                created: *mut u64,
                exit: *mut u64,
                kernel: *mut u64,
                user: *mut u64,
            ) -> i32;
        }
        #[link(name = "psapi")]
        extern "system" {
            fn GetProcessMemoryInfo(p: isize, info: *mut MemoryCounters, size: u32) -> i32;
        }
        let mut m = MemoryCounters {
            size: std::mem::size_of::<MemoryCounters>() as u32,
            ..Default::default()
        };
        let (mut c, mut e, mut k, mut u) = (0, 0, 0, 0);
        unsafe {
            let p = GetCurrentProcess();
            assert_ne!(GetProcessTimes(p, &mut c, &mut e, &mut k, &mut u), 0);
            assert_ne!(GetProcessMemoryInfo(p, &mut m, m.size), 0);
        }
        ((k + u) as f64 / 10_000.0, m.ws, m.private)
    }
    #[cfg(not(windows))]
    {
        (0., 0, 0)
    }
}

fn hash_pixels(h: &mut u64, pixels: &[u8]) {
    // Hash every byte; the equivalence pass is outside the timed runs.
    for &b in pixels {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(1099511628211);
    }
}

pub fn run(path: &Path) -> Result<()> {
    let proc_start = measure();
    let cfg = Config::default();
    let start = Instant::now();
    let mut renderer = RigVectorRenderer::new(384, 384, cfg.theme)?;
    renderer.set_seed_color(cfg.cursor_seed_color);
    let overlay = OverlayWindow::new(384, 384)?;
    let init_ms = start.elapsed().as_secs_f64() * 1e3;
    let after_init = measure();
    let mut cases = Vec::new();
    // Separate continuous moves, exact morphs, radial/dash and unchanged/static frames.
    for group in ["idle", "normal", "morph", "wait", "mixed", "gui_colors"] {
        let count = if group == "idle" { 120 } else { 360 };
        let frame = |i: usize| {
            let q = (i % 97) as f32 / 97.0;
            let moving = FrameTransform {
                drag_offset: FrameTransform::default().drag_offset,
                ..Default::default()
            };
            let mut t = moving;
            t.time_sec = i as f64 / 165.;
            t.drag_offset.x = (q * 6.28).sin() * 4.;
            t.drag_offset.y = (q * 6.28).cos() * 2.;
            t.angle_rad = q * 0.5;
            t.primary_press = q;
            t.motion_style = MotionStyle::ElasticBend;
            let kind = match group {
                "idle" => {
                    t = FrameTransform::default();
                    CursorKind::Normal
                }
                "normal" => CursorKind::Normal,
                "morph" => {
                    t.morph_from = Some(CursorKind::Normal);
                    t.morph_t = q;
                    CursorKind::Text
                }
                "wait" => CursorKind::Wait,
                _ => match i % 4 {
                    0 => CursorKind::Normal,
                    1 => CursorKind::Text,
                    2 => CursorKind::Wait,
                    _ => {
                        t.morph_from = Some(CursorKind::Normal);
                        t.morph_t = q;
                        CursorKind::Text
                    }
                },
            };
            (kind, t)
        };
        if group == "gui_colors" {
            let mut hash = 0u64;
            let start = Instant::now();
            let cpu0 = measure().0;
            for _ in 0..count {
                let c = cursor_render::color_palette::resolve_md3_ui_colors(
                    cfg.cursor_seed_color,
                    ThemeVariant::Light,
                );
                hash = hash.wrapping_add(u64::from(c.primary[0]));
                std::hint::black_box(c);
            }
            let m = measure();
            cases.push(json!({"case":group,"n":count,"wall_ms":start.elapsed().as_secs_f64()*1e3,"cpu_ms":m.0-cpu0,"ws":m.1,"private":m.2,"signature":hash}));
            continue;
        }
        let mut render_ms = 0.;
        let mut submit_ms = 0.;
        let mut cold_ms = 0.;
        let first = frame(0);
        let s = Instant::now();
        renderer.render_frame(first.0, &first.1)?;
        cold_ms += s.elapsed().as_secs_f64() * 1e3;
        let cpu0 = measure().0;
        let start = Instant::now();
        for i in 0..count {
            let (kind, t) = frame(i);
            let s = Instant::now();
            renderer.render_frame(kind, &t)?;
            render_ms += s.elapsed().as_secs_f64() * 1e3;
            let s = Instant::now();
            overlay.present_rgba_premultiplied(
                384,
                384,
                renderer.frame_pixels(),
                i as i32 % 50,
                0,
            )?;
            submit_ms += s.elapsed().as_secs_f64() * 1e3;
        }
        let elapsed = start.elapsed().as_secs_f64() * 1e3;
        let m = measure();
        let mut hash = 14695981039346656037u64;
        let mut crop_pixel_count=0usize;
        let mut max_crop=0usize;
        for i in 0..count {
            let (kind, t) = frame(i);
            renderer.render_frame(kind, &t)?;
            hash_pixels(&mut hash, renderer.frame_pixels());
            // Derive exactly how many pixel bytes the transparent crop submits; not a
            // claim about process RAM, DWM internal allocation, or physical panel traffic.
            let (mut l,mut top,mut r,mut b)=(384,384,0,0);
            for (i,p) in renderer.frame_pixels().chunks_exact(4).enumerate() {
                if p[3]!=0 {let (x,y)=(i%384,i/384);l=l.min(x);r=r.max(x+1);top=top.min(y);b=b.max(y+1);}
            }
            let crop=if b==0 {1} else {(r-l)*(b-top)};
            crop_pixel_count+=crop;max_crop=max_crop.max(crop);
        }
        cases.push(json!({"crop_pixel_bytes":crop_pixel_count*4,"uncropped_pixel_bytes":count*384*384*4,"max_crop_pixel_bytes":max_crop*4,"case":group,"n":count,"first_frame_ms":cold_ms,"wall_ms":elapsed,"cpu_ms":m.0-cpu0,"render_ms":render_ms,"submit_ms":submit_ms,"ws":m.1,"private":m.2,"pixel_hash":format!("{hash:016x}")}));
    }
    // Include a real idle wait sample -- neither revision should redraw continuously at rest.
    let mut timer = HighResTimerGuard::default();
    timer.set_active(true);
    // Fixed 165Hz, equal number of submissions and fixed Wall workload; no hardware refresh claims.
    let initial = measure();
    let start = Instant::now();
    for i in 0..330 {
        let t = FrameTransform {
            angle_rad: i as f32 / 100.,
            time_sec: i as f64 / 165.,
            ..Default::default()
        };
        renderer.render_frame(CursorKind::Normal, &t)?;
        overlay.present_rgba_premultiplied(384, 384, renderer.frame_pixels(), i % 50, 0)?;
        std::thread::sleep(
            (start + Duration::from_secs_f64((i + 1) as f64 / 165.))
                .saturating_duration_since(Instant::now()),
        );
    }
    timer.set_active(false);
    let m = measure();
    cases.push(json!({"case":"paced_165","n":330,"wall_ms":start.elapsed().as_secs_f64()*1e3,"cpu_ms":m.0-initial.0,"ws":m.1,"private":m.2}));
    let initial = measure();
    let start = Instant::now();
    for _ in 0..500 {
        std::thread::sleep(Duration::from_millis(4));
    }
    let m = measure();
    cases.push(json!({"case":"no_redraw_idle","n":0,"wall_ms":start.elapsed().as_secs_f64()*1e3,"cpu_ms":m.0-initial.0,"ws":m.1,"private":m.2}));
    let result: Value = json!({"init_ms":init_ms,"startup_ws":proc_start.1,"startup_private":proc_start.2,"init_ws":after_init.1,"init_private":after_init.2,"cases":cases});
    std::fs::write(path, serde_json::to_vec_pretty(&result)?)?;
    Ok(())
}
