use crate::failure;
use anyhow::{Context, Result, ensure};
use reqwest::{
    Url,
    blocking::{Client, RequestBuilder},
    redirect::Policy,
};
use serde_json::Value;
use std::{io::Read, time::Duration};

pub struct Api {
    base: String,
    token: String,
    client: Client,
}

pub fn endpoint(input: &str) -> Result<String> {
    let url = Url::parse(input).map_err(|_| failure(2, "invalid server URL"))?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !(url.scheme() == "https" || (local && url.scheme() == "http"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(failure(
            2,
            "use an HTTPS origin without credentials or a loopback HTTP origin",
        ));
    }
    Ok(url.origin().ascii_serialization())
}

impl Api {
    pub fn new(base: &str, token: &str) -> Result<Self> {
        Ok(Self {
            base: endpoint(base)?,
            token: token.to_owned(),
            client: Client::builder()
                .redirect(Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(30))
                .build()
                .context("cannot initialize HTTP client")?,
        })
    }
    fn send(&self, mut req: RequestBuilder) -> Result<Value> {
        if !self.token.is_empty() {
            req = req.bearer_auth(&self.token);
        }
        let response = req
            .send()
            .map_err(|_| failure(4, "server unavailable or TLS verification failed"))?;
        let status = response.status();
        let mut bytes = Vec::new();
        response
            .take(16 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| failure(4, "response interrupted"))?;
        ensure!(bytes.len() <= 16 * 1024 * 1024, "server response too large");
        let body = serde_json::from_slice::<Value>(&bytes);
        if !status.is_success() {
            let code = match status.as_u16() {
                401 | 403 => 3,
                429 | 500..=599 | 408 => 4,
                400 | 422 => 2,
                _ => 5,
            };
            let kind = body
                .as_ref()
                .ok()
                .and_then(|b| b["code"].as_str())
                .filter(|s| s.len() <= 40 && s.bytes().all(|c| c.is_ascii_uppercase() || c == b'_'))
                .unwrap_or("REQUEST_FAILED");
            return Err(failure(code, format!("{kind} (HTTP {})", status.as_u16())));
        }
        body.context("invalid server response")
    }
    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.send(self.client.post(format!("{}{path}", self.base)).json(body))
    }
    pub fn verify(&self) -> Result<Value> {
        let health = self.send(self.client.get(format!("{}/v1/health", self.base)))?;
        ensure!(health["version"] == 1, "unsupported server version");
        self.send(self.client.get(format!("{}/v1/me", self.base)))
    }
    pub fn append(&self, header: &Value, block: &[u8]) -> Result<Value> {
        ensure!(
            !block.is_empty() && block.len() <= maana_core::BLOCK_LIMIT,
            "invalid block length"
        );
        let header = serde_json::to_vec(header)?;
        ensure!(header.len() <= 8192, "header too large");
        let body = [&(header.len() as u32).to_be_bytes()[..], &header, block].concat();
        self.send(
            self.client
                .post(format!("{}/v1/sync/append", self.base))
                .header("Content-Type", "application/octet-stream")
                .body(body),
        )
    }
    pub fn delete(&self, id: &str) -> Result<Value> {
        ensure!(
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid session ID"
        );
        self.send(
            self.client
                .delete(format!("{}/v1/sessions/{id}", self.base)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_transport() {
        for url in [
            "http://team.test",
            "https://user:pass@team.test",
            "https://team.test/?secret",
            "file:///tmp/x",
            "https://team.test/api",
        ] {
            assert!(endpoint(url).is_err());
        }
        assert_eq!(
            endpoint("http://127.0.0.1:8080/").as_deref().ok(),
            Some("http://127.0.0.1:8080")
        );
    }
}
