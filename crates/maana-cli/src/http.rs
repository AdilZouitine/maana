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
            "https://:password@team.test",
            "https://user@team.test",
            "https://team.test/#private",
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

#[cfg(test)]
mod transport {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
    };

    #[test]
    fn verify_checks_version_then_authenticates_device() -> Result<()> {
        let socket = TcpListener::bind("127.0.0.1:0")?;
        let api = Api::new(&format!("http://{}", socket.local_addr()?), "fixture")?;
        let worker = std::thread::spawn(move || -> Result<()> {
            for (path, status, body) in [
                ("health", 200, r#"{"version":1}"#),
                ("me", 200, r#"{"device":"verified"}"#),
                ("health", 200, r#"{"version":2}"#),
                ("health", 403, r#"{"code":"DENIED"}"#),
                ("health", 500, r#"{"code":"SECRET: invalid"}"#),
                (
                    "health",
                    400,
                    r#"{"code":"THIS_CODE_EXCEEDS_THE_ALLOWED_RESPONSE_LENGTH"}"#,
                ),
            ] {
                let (mut client, _) = socket.accept()?;
                let mut lines = BufReader::new(&client).lines();
                let request = lines.next().context("missing request")??;
                assert_eq!(request, format!("GET /v1/{path} HTTP/1.1"));
                let mut authorized = false;
                for line in lines {
                    let line = line?;
                    if line.is_empty() {
                        break;
                    }
                    authorized |= line.eq_ignore_ascii_case("authorization: Bearer fixture");
                }
                ensure!(authorized, "missing credentials");
                let response = format!(
                    "HTTP/1.1 {status} Response\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                client.write_all(response.as_bytes())?;
            }
            Ok(())
        });
        assert_eq!(api.verify()?["device"], "verified");
        assert_eq!(
            api.verify()
                .err()
                .context("accepted wrong protocol")?
                .to_string(),
            "unsupported server version"
        );
        for (code, message) in [
            (3, "DENIED (HTTP 403)"),
            (4, "REQUEST_FAILED (HTTP 500)"),
            (2, "REQUEST_FAILED (HTTP 400)"),
        ] {
            let error = api.verify().err().context("accepted failed request")?;
            assert_eq!(crate::error_code(&error), code);
            assert_eq!(error.to_string(), message);
        }
        worker.join().map_err(|_| anyhow::anyhow!("stub failed"))?
    }

    #[test]
    fn response_cap_accepts_exact_limit_and_detects_one_extra_byte() -> Result<()> {
        let socket = TcpListener::bind("127.0.0.1:0")?;
        let api = Api::new(&format!("http://{}", socket.local_addr()?), "")?;
        let worker = std::thread::spawn(move || -> Result<()> {
            let mut payload = vec![b' '; 16_777_216];
            payload[0] = b'[';
            payload[16_777_215] = b']';
            for _ in 0..2 {
                let (mut client, _) = socket.accept()?;
                for line in BufReader::new(&client).lines() {
                    let line = line?;
                    ensure!(
                        !line.to_ascii_lowercase().starts_with("authorization:"),
                        "sent empty credential"
                    );
                    if line.is_empty() {
                        break;
                    }
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    payload.len()
                );
                client.write_all(response.as_bytes())?;
                client.write_all(&payload)?;
                payload.push(b' ');
            }
            Ok(())
        });
        assert_eq!(api.delete("a-b")?, serde_json::json!([]));
        assert_eq!(
            api.delete("b-c")
                .err()
                .context("accepted oversized response")?
                .to_string(),
            "server response too large"
        );
        worker.join().map_err(|_| anyhow::anyhow!("stub failed"))?
    }
}
