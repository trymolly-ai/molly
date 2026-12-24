//! Resolve the top document through Chromium before running a page action. The engine
//! verifies the document's frame and the object returned by DOM.resolveNode.

use serde_json::{Value, json};

use crate::browser_agent::Devtools;

pub struct Document {
    pub tab: u64,
    pub req: u64,
    resolving: bool,
}

impl Document {
    pub fn start(host: &mut impl Devtools, tab: u64) -> Result<Self, String> {
        let req = host.send(tab, "DOM.getDocument", json!({"depth": 0}))?;
        Ok(Self { tab, req, resolving: false })
    }

    pub fn poll(&mut self, host: &mut impl Devtools) -> Result<Option<String>, String> {
        let Some(reply) = host.take(self.req) else { return Ok(None) };
        let reply = reply.map_err(page_error)?;
        if self.resolving {
            let id = reply
                .pointer("/object/objectId")
                .and_then(Value::as_str)
                .ok_or("The document is no longer available.")?;
            return Ok(Some(id.to_owned()));
        }
        let node = reply.pointer("/root/backendNodeId").and_then(Value::as_i64).ok_or("The page has no document.")?;
        self.req = host.send(self.tab, "DOM.resolveNode", json!({"backendNodeId": node}))?;
        self.resolving = true;
        Ok(None)
    }
}

pub fn page_error(err: Value) -> String {
    err["message"].as_str().unwrap_or("The page is no longer available.").to_owned()
}

pub fn call(host: &mut impl Devtools, tab: u64, id: &str, expression: &str) -> Result<u64, String> {
    let params = json!({
        "objectId": id,
        "functionDeclaration": format!("function() {{ return ({expression}); }}"),
        "awaitPromise": true,
        "returnByValue": true,
    });
    host.send(tab, "Runtime.callFunctionOn", params)
}

pub fn release(host: &mut impl Devtools, tab: u64, id: &str) {
    if let Ok(req) = host.send(tab, "Runtime.releaseObject", json!({"objectId": id})) {
        host.discard(req);
    }
}
