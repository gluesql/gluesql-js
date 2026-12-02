use {
    crate::{
        dump,
        payload::{convert, convert_to_js_value},
        team::{self, Execution},
        utils,
    },
    gloo_utils::format::JsValueSerdeExt,
    gluesql_core::prelude::Glue as CoreGlue,
    gluesql_opfs_storage::RedbStorage,
    js_sys::Promise,
    serde_json::json,
    wasm_bindgen::prelude::*,
};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console)]
    fn debug(s: &str);
}

#[wasm_bindgen]
pub struct Glue {
    inner: CoreGlue<RedbStorage>,
}

#[wasm_bindgen]
pub async fn load(namespace: Option<String>) -> Result<Glue, JsValue> {
    utils::set_panic_hook();

    let namespace = namespace.unwrap_or_else(|| "gluesql".to_owned());
    let storage = gluesql_opfs_storage::open(&namespace)
        .await
        .map_err(|error| JsValue::from_str(&error.to_string()))?;

    debug(&format!("[GlueSQL] opfs build loaded: {namespace}"));

    Ok(Glue {
        inner: CoreGlue::new(storage),
    })
}

#[allow(clippy::unused_unit)]
#[wasm_bindgen]
impl Glue {
    pub fn query(&mut self, sql: String) -> Promise {
        match self.inner.execute(sql) {
            Ok(payloads) => Promise::resolve(&convert_to_js_value(payloads)),
            Err(error) => Promise::reject(&JsValue::from_str(&error.to_string())),
        }
    }

    pub fn dump(&mut self, options: &JsValue) -> Promise {
        match dump::dump(&mut self.inner.storage, utils::dump_with_schema(options)) {
            Ok(sql) => Promise::resolve(&JsValue::from_str(&sql)),
            Err(error) => Promise::reject(&JsValue::from_str(&error.to_string())),
        }
    }

    pub fn restore(&mut self, sql: &str) -> Promise {
        match dump::restore_in_transaction(&mut self.inner, sql) {
            Ok(()) => Promise::resolve(&JsValue::UNDEFINED),
            Err(error) => Promise::reject(&JsValue::from_str(&error.to_string())),
        }
    }

    #[wasm_bindgen(js_name = teamExecute)]
    pub fn team_execute(&mut self, sql: &str) -> Promise {
        settle(team::execute(&mut self.inner, sql).map(|execution| {
            let value = match execution {
                Execution::Done(payloads) => json!({ "result": convert(payloads) }),
                Execution::Pending(write) => json!({
                    "result": convert(write.payloads),
                    "write": { "file": write.file, "base": write.base },
                }),
            };

            JsValue::from_serde(&value).unwrap()
        }))
    }

    #[wasm_bindgen(js_name = teamCommit)]
    pub fn team_commit(&mut self, version: &str) -> Promise {
        settle(team::commit_write(&mut self.inner, version).map(|()| JsValue::UNDEFINED))
    }

    #[wasm_bindgen(js_name = teamAbort)]
    pub fn team_abort(&mut self) -> Promise {
        settle(team::abort_write(&mut self.inner).map(|()| JsValue::UNDEFINED))
    }

    #[wasm_bindgen(js_name = teamLoad)]
    pub fn team_load(&mut self, file: &str, version: &str) -> Promise {
        settle(team::load(&mut self.inner, file, version).map(|()| JsValue::UNDEFINED))
    }

    #[wasm_bindgen(js_name = teamDump)]
    pub fn team_dump(&mut self, options: &JsValue) -> Promise {
        settle(
            team::dump(&mut self.inner, utils::dump_with_schema(options))
                .map(|sql| JsValue::from_str(&sql)),
        )
    }

    #[wasm_bindgen(js_name = teamBase)]
    pub fn team_base(&mut self) -> Promise {
        settle(team::base(&mut self.inner).map(|base| base.map_or(JsValue::NULL, JsValue::from)))
    }
}

fn settle(result: dump::Result<JsValue>) -> Promise {
    match result {
        Ok(value) => Promise::resolve(&value),
        Err(error) => Promise::reject(&JsValue::from_str(&error.to_string())),
    }
}
