//! The ComVOIP core as a WebAssembly module, for the web app's worker.
//!
//! Build: `cargo build -p comvoip-wasm --release --target
//! wasm32-unknown-unknown`, then `wasm-bindgen --target web` (or `nodejs`)
//! on the output. The app's bindings arrive with the web app; this module
//! exports what the build itself must prove: the encryption core runs here.

use wasm_bindgen::prelude::*;

/// Runs the group-size benchmark and returns its result as JSON:
/// `{"size":…,"setup_ms":…,"remove_ms":…,"add_ms":…,"process_ms":…,"open_ms":…}`.
#[wasm_bindgen]
pub fn benchmark(size: usize) -> Result<String, JsError> {
    let result = comvoip_core::encryption::benchmark(size, &js_sys::Date::now)
        .map_err(|e| JsError::new(&e.to_string()))?;
    Ok(format!(
        "{{\"size\":{},\"setup_ms\":{:.1},\"remove_ms\":{:.1},\"add_ms\":{:.1},\"process_ms\":{:.1},\"open_ms\":{:.3}}}",
        result.size,
        result.setup_ms,
        result.remove_ms,
        result.add_ms,
        result.process_ms,
        result.open_ms
    ))
}
