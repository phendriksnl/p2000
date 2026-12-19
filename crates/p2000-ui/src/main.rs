//! Binaire entry voor de webapp (WebAssembly in de browser) en voor native ontwikkelen.
//! De `App` en alle modules staan in de lib (`lib.rs`), zodat ze ook door de Android-build gedeeld worden.

use p2000_ui::App;

#[cfg(target_arch = "wasm32")]
fn main() {
    use eframe::wasm_bindgen::JsCast as _;

    console_error_panic_hook::set_once();
    eframe::WebLogger::init(log::LevelFilter::Info).ok();

    wasm_bindgen_futures::spawn_local(async {
        let document = web_sys::window().and_then(|w| w.document()).expect("geen document");
        let canvas = document
            .get_element_by_id("p2000")
            .expect("canvas #p2000 ontbreekt")
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .expect("#p2000 is geen canvas");
        let res = eframe::WebRunner::new()
            .start(canvas, eframe::WebOptions::default(), Box::new(|cc| Ok(Box::new(App::new(cc, None)))))
            .await;
        if let Some(el) = document.get_element_by_id("laden") {
            match res {
                Ok(()) => el.remove(),
                Err(e) => el.set_inner_html(&format!("<p>Starten mislukt: {e:?}</p>")),
            }
        }
    });
}

/// Native, om te ontwikkelen: `cargo run -p p2000-ui -- http://10.10.30.144:8080`
#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result {
    let basis = std::env::args().nth(1).unwrap_or_else(|| "http://127.0.0.1:8080".into());
    eframe::run_native(
        "P2000",
        eframe::NativeOptions::default(),
        Box::new(move |cc| Ok(Box::new(App::new(cc, Some(basis))))),
    )
}
