//! A window for egui that the processor draws alone (soft.rs), on Linux with Wayland. The same folder is in floppaos (emoji picker),
//! floppa-notepad, floppa-shot, floppa-streamchat, floppa-files and floppa-task-manager: a change goes into all of them.
#[cfg(target_os = "linux")]
mod soft;
#[cfg(target_os = "linux")]
pub use soft::{App, font, picture, run};
#[cfg(all(not(feature = "eframe"), target_os = "linux"))]
pub use soft::start;

#[cfg(all(feature = "emoji", target_os = "linux"))]
pub mod emoji;

#[cfg(feature = "eframe")]
mod like_eframe {
    use eframe::{AppCreator, NativeOptions, Result};

    #[cfg(target_os = "linux")]
    struct Whole<'a>(Box<dyn eframe::App + 'a>, eframe::Frame);

    #[cfg(target_os = "linux")]
    impl crate::soft::App for Whole<'_> {
        fn ui(&mut self, ui: &mut eframe::egui::Ui) {
            self.0.ui(ui, &mut self.1);
        }
        fn logic(&mut self, ctx: &eframe::egui::Context) {
            self.0.logic(ctx, &mut self.1);
        }
        fn input(&mut self, ctx: &eframe::egui::Context, i: &mut eframe::egui::RawInput) {
            self.0.raw_input_hook(ctx, i);
        }
        fn exit(&mut self) {
            self.0.on_exit(None);
        }
        fn hidden_is_enough(&self) -> bool {
            true
        }
        fn back(&self, ctx: &eframe::egui::Context) -> eframe::egui::Color32 {
            let [r, g, b, a] = self.0.clear_color(&ctx.global_style().visuals).map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8);
            eframe::egui::Color32::from_rgba_premultiplied(r, g, b, a)
        }
    }

    #[cfg(target_os = "linux")]
    type Handles = (winit::raw_window_handle::RawDisplayHandle, winit::raw_window_handle::RawWindowHandle);
    #[cfg(target_os = "linux")]
    thread_local!(static HANDLES: std::cell::Cell<Option<Handles>> = const { std::cell::Cell::new(None) });

    /// Starts another program, whose window gets the keyboard
    #[cfg(target_os = "linux")]
    pub fn start(mut c: std::process::Command) {
        if HANDLES.get().is_some() {
            crate::soft::start(c);
        } else {
            let _ = c.spawn();
        }
    }

    /// While the app is made: its window. None when eframe opened it, then `cc` knows it
    #[cfg(target_os = "linux")]
    pub fn handles() -> Option<Handles> {
        HANDLES.get()
    }

    /// A font file (on Linux only looked into, see soft.rs)
    #[cfg(not(target_os = "linux"))]
    pub fn font(file: &std::path::Path) -> Option<eframe::egui::FontData> {
        Some(eframe::egui::FontData::from_owned(std::fs::read(file).ok()?))
    }

    /// Opens the app's window and stays until it is closed. On Linux (with Wayland, or also X11 with the feature x11) the processor draws it: no graphics driver is
    /// loaded, which takes more memory than the whole app, and none of the graphics card's memory is used. Everywhere else, and
    /// if that fails, the graphics card (FLOPPA_GRAPHICS_CARD=1 chooses it, for comparing).
    pub fn open(name: &str, options: NativeOptions, make: AppCreator<'_>) -> Result {
        #[cfg(all(feature = "emoji", target_os = "linux"))]
        let make: AppCreator<'_> = Box::new(move |cc| {
            crate::emoji::in_color(&cc.egui_ctx);
            make(cc)
        });
        #[cfg(target_os = "linux")]
        if std::env::var_os("FLOPPA_GRAPHICS_CARD").is_none() && (cfg!(feature = "x11") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) && options.event_loop_builder.is_none()) {
            let make = std::cell::Cell::new(Some(make));
            // the only wish an app has here is X11
            let r = crate::soft::run_on(options.event_loop_builder.is_some(), options.viewport.clone(), |ctx, w| {
                use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};
                HANDLES.set(Some((w.display_handle()?.as_raw(), w.window_handle()?.as_raw())));
                let cc = eframe::CreationContext::_new_kittest(ctx.clone());
                let app = make.take().ok_or("once")?(&cc).map_err(|e| e.to_string())?;
                Ok(Whole(app, eframe::Frame::_new_kittest()))
            });
            match (r, make.take()) {
                (Ok(()), _) => return Ok(()),
                (Err(e), None) => {
                    eprintln!("the window closed: {e}");
                    std::process::exit(1);
                }
                // nothing was opened yet
                (Err(_), Some(m)) => return eframe::run_native(name, options, m),
            }
        }
        eframe::run_native(name, options, make)
    }
}
#[cfg(feature = "eframe")]
pub use like_eframe::open;
#[cfg(all(feature = "eframe", not(target_os = "linux")))]
pub use like_eframe::font;
#[cfg(all(feature = "eframe", target_os = "linux"))]
pub use like_eframe::{handles, start};
