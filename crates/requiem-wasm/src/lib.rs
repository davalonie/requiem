//! Browser binding of Requiem Core (#68). JSON in, JSON out: the same documents as the native contract tests.

use requiem_contract::{Input, Variant};
use requiem_core::offline::{Chooser, CopyRequest, saving};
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

/// Which copy of a song each load asks for (#70).
#[wasm_bindgen]
#[derive(Default)]
pub struct WasmCopies {
    inner: Chooser,
}

#[wasm_bindgen]
impl WasmCopies {
    #[wasm_bindgen(constructor)]
    pub fn new() -> WasmCopies {
        WasmCopies::default()
    }

    /// `request`: a [`CopyRequest`] document. Returns a [`requiem_contract::CopyChoice`] document or `null`.
    pub fn choose(&mut self, request: &str, now_ms: f64) -> Result<String, JsError> {
        let request: CopyRequest = serde_json::from_str(request)?;
        Ok(serde_json::to_string(
            &self.inner.choose(&request, now_ms as u64),
        )?)
    }

    /// Whether songs started now would be asked in their data-saving copy.
    pub fn saving(&self, request: &str) -> Result<bool, JsError> {
        let request: CopyRequest = serde_json::from_str(request)?;
        Ok(saving(request.saver, request.connection))
    }

    /// The server could not give `variant` (`"ahorro"`, `"ligera"`…) at the start: the next one, or `null`.
    pub fn refused(
        &mut self,
        request: &str,
        variant: &str,
        now_ms: f64,
    ) -> Result<String, JsError> {
        let request: CopyRequest = serde_json::from_str(request)?;
        let variant: Variant = serde_json::from_value(variant.into())?;
        Ok(serde_json::to_string(&self.inner.refused(
            &request,
            variant,
            now_ms as u64,
        ))?)
    }
}

/// The contract version this build speaks.
#[wasm_bindgen(js_name = contractVersion)]
pub fn contract_version() -> u32 {
    requiem_contract::CONTRACT_VERSION
}
