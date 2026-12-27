//! p2000-ui — egui-frontend voor `p2000-web`. Eén codebase, drie doelen:
//! - **web** (WebAssembly): `main.rs` start de `App` op een canvas (zie `scripts/build-web.sh`);
//! - **native (ontwikkelen)**: `cargo run -p p2000-ui -- http://…`;
//! - **Android**: `android_main` hieronder draait dezelfde `App` via eframe + wgpu (feature `android`).

pub mod api_docs;
pub mod app;
pub mod builder;
pub mod geo;
pub mod iconen;
pub mod kaartlagen;
pub mod lagen;
pub mod replay;
pub mod stijl;
pub mod tabel;
pub mod wind;

pub use app::App;

/// Android-entry (native-activity): dezelfde egui-`App`, met de wgpu-renderer.
#[cfg(target_os = "android")]
#[no_mangle]
fn android_main(android_app: winit::platform::android::activity::AndroidApp) {
    use eframe::NativeOptions;
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info).with_tag("p2000"),
    );
    std::panic::set_hook(Box::new(|info| {
        log::error!("PANIC: {info}");
    }));
    log::info!("android_main start");
    // De interne datamap delen met de app: daar schrijft Kotlin het FCM-token en leest/schrijft de app het pushfilter
    // én de eframe-opslag (zonder `persistence_path` vindt eframe op Android geen data_dir).
    let data_dir = android_app.internal_data_path();
    app::zet_push_dir(data_dir.clone());
    let persistence_path = data_dir.map(|d| {
        let files = d.join("files");
        let base = if files.is_dir() { files } else { d };
        base.join("app.ron")
    });
    // walkers gebruikt op native reqwest+rustls voor de kaarttegels; die vraagt een crypto-provider vooraf.
    let _ = rustls::crypto::ring::default_provider().install_default();
    // We compileren voor Android met alleen de wgpu-renderer (glow/glutin werkt daar niet); dus expliciet kiezen.
    let opties = NativeOptions {
        android_app: Some(android_app),
        renderer: eframe::Renderer::Wgpu,
        persistence_path,
        ..Default::default()
    };
    match eframe::run_native(
        "P2000",
        opties,
        Box::new(|cc| Ok(Box::new(App::new(cc, Some("https://p2000.barfu.nl".into()))))),
    ) {
        Ok(()) => log::info!("run_native afgesloten"),
        Err(e) => log::error!("run_native fout: {e}"),
    }
    // winit staat maar één EventLoop per proces toe; Android houdt het proces na het sluiten in leven, waardoor
    // een nieuwe start "EventLoop can't be recreated" geeft. Afsluiten zorgt dat elke start een vers proces is.
    std::process::exit(0);
}
