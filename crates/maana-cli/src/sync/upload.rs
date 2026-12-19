use super::*;
use crate::{Failure, failure};
use maana_core::BLOCK_LIMIT;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) trait Remote {
    fn inspect(&self, key: &Value) -> Result<Value>;
    fn append_bytes(&self, header: &Value, bytes: &[u8]) -> Result<Value>;
}
impl Remote for Api {
    fn inspect(&self, key: &Value) -> Result<Value> {
        self.post("/v1/sync/inspect", key)
    }
    fn append_bytes(&self, header: &Value, bytes: &[u8]) -> Result<Value> {
        self.append(header, bytes)
    }
}

fn offset(response: &Value) -> Result<usize> {
    let end = response["end"].as_str().context("missing end")?;
    ensure!(
        !end.is_empty() && end.bytes().all(|b| b.is_ascii_digit()),
        "invalid offset"
    );
    Ok(end.parse()?)
}

fn check_id(expected: &mut Option<String>, response: &Value) -> Result<()> {
    let id = response["id"].as_str().context("missing session ID")?;
    ensure!(
        !id.is_empty() && expected.as_ref().is_none_or(|old| old == id),
        "session identity changed"
    );
    *expected = Some(id.to_owned());
    Ok(())
}

pub(super) fn retry_delay(base_ms: u64, millis: u32) -> Duration {
    Duration::from_millis(base_ms).saturating_add(Duration::from_millis(u64::from(millis % 100)))
}

pub(super) fn send(
    api: &impl Remote,
    item: &Session,
    bytes: &[u8],
) -> Result<Option<(String, usize)>> {
    let key = json!({"provider":item.provider,"native_id":item.native_id,"repo":item.repo});
    let mut uploaded = 0;
    let mut id = None;
    let mut block = BLOCK_LIMIT;
    let mut backoff = [200_u64, 400, 800].into_iter();
    loop {
        let mut reconcile = || -> Result<bool> {
            let response = api.inspect(&key)?;
            let mut start = offset(&response)?;
            match response["status"].as_str() {
                Some("DELETED") => return Ok(false),
                Some("ABSENT") if start == 0 && id.is_none() => {}
                Some("LIVE") => {
                    check_id(&mut id, &response)?;
                    if start > bytes.len() || response["sha256"] != digest(&bytes[..start]) {
                        return Err(failure(
                            5,
                            "CONFLICT: local transcript diverges from committed prefix",
                        ));
                    }
                }
                _ => bail!("unexpected inspection result"),
            }
            while start < bytes.len() {
                let next = bytes.len().min(start.saturating_add(block));
                let chunk = &bytes[start..next];
                let mut header = key.clone();
                header["version"] = json!(1);
                header["offset"] = Value::String(start.to_string());
                let ack = match api.append_bytes(&header, chunk) {
                    Ok(ack) => ack,
                    Err(err)
                        if err
                            .downcast_ref::<Failure>()
                            .is_some_and(|f| f.message.contains("(HTTP 413)")) =>
                    {
                        let half = chunk.len() / 2;
                        if half == 0 {
                            return Err(err);
                        }
                        block = half;
                        continue;
                    }
                    Err(err) => return Err(err),
                };
                check_id(&mut id, &ack)?;
                ensure!(
                    matches!(
                        ack["status"].as_str(),
                        Some("COMMITTED" | "ALREADY_COMMITTED")
                    ) && offset(&ack)? >= next,
                    "invalid upload acknowledgement"
                );
                // Another device may already be ahead. Never skip unchecked bytes.
                uploaded += next - start;
                start = next;
            }
            Ok(true)
        };
        match reconcile() {
            Ok(false) => return Ok(None),
            Ok(true) => return Ok(Some((id.context("missing session ID")?, uploaded))),
            Err(e)
                if e.downcast_ref::<Failure>()
                    .is_some_and(|f| f.code == 4 || f.message.starts_with("GAP ")) =>
            {
                let Some(delay) = backoff.next() else {
                    return Err(e);
                };
                let millis = SystemTime::now()
                    .duration_since(UNIX_EPOCH)?
                    .subsec_millis();
                std::thread::sleep(retry_delay(delay, millis));
            }
            Err(e) => return Err(e),
        }
    }
}
