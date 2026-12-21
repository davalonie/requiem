//! Browser binding of Requiem Core (#68). JSON in, JSON out: the same documents as the native contract tests.

use requiem_contract::Input;
use requiem_core::{Config, Saved, Session};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub struct WasmSession {
    inner: Session,
}

#[wasm_bindgen]
impl WasmSession {
    /// `config`: a [`Config`] document (session id, account key, seed, capabilities, rules).
    #[wasm_bindgen(constructor)]
    pub fn new(config: &str) -> Result<WasmSession, JsError> {
        let config: Config = serde_json::from_str(config)?;
        Ok(WasmSession {
            inner: Session::new(config),
        })
    }

    pub fn restore(saved: &str) -> Result<WasmSession, JsError> {
        let saved: Saved = serde_json::from_str(saved)?;
        let inner = Session::restore(saved).map_err(|e| JsError::new(&format!("{:?}", e.code)))?;
        Ok(WasmSession { inner })
    }

    /// Feed one [`Input`] document; returns the [`requiem_core::Output`] document.
    pub fn handle(&mut self, input: &str) -> Result<String, JsError> {
        let input: Input = serde_json::from_str(input)?;
        Ok(serde_json::to_string(&self.inner.handle(input))?)
    }

    pub fn snapshot(&self) -> Result<String, JsError> {
        Ok(serde_json::to_string(self.inner.snapshot())?)
    }

    pub fn save(&self) -> Result<String, JsError> {
        Ok(serde_json::to_string(&self.inner.save())?)
    }
}

/// The contract version this build speaks.
#[wasm_bindgen(js_name = contractVersion)]
pub fn contract_version() -> u32 {
    requiem_contract::CONTRACT_VERSION
}
