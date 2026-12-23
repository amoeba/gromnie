use wasm_bindgen::JsValue;

pub(crate) fn js_error(err: impl std::fmt::Display) -> JsValue {
    JsValue::from_str(&err.to_string())
}

pub(crate) fn log_error(message: &str) {
    web_sys::console::error_1(&message.into());
}
