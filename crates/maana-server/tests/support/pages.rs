use super::*;

#[tokio::test]
#[ignore = "needs dedicated MAANA_TEST_DATABASE_URL with CREATEDB"]
async fn indexed_offsets_and_pages_survive_rebuilding() -> Test<()> {
    isolated(check_pages).await
}

async fn check_pages(url: String) -> Test<()> {
    let s = server(&url)?;
    let auth = exchange(&s, &invite(&url, "reader")?).await?;
    let token = auth["token"].as_str().ok_or("missing device")?;
    let text = format!("{}\nneedle\n{}\n", "a".repeat(150), "b".repeat(150));
    let session = append(&s, token, 0, text.as_bytes()).await?;
    let id = session["id"].as_str().ok_or("session")?;
    let first = post(&s, token, "sessions/read", json!({"id":id,"length":200})).await?;
    let cursor = first["next_cursor"].as_str().ok_or("missing cursor")?;
    for (field, value) in [
        ("length", json!(200)),
        ("revision", session["end"].clone()),
        ("start", json!("200")),
    ] {
        let mut req = json!({"id":id,"cursor":cursor});
        req[field] = value;
        assert_eq!(
            post(&s, token, "sessions/read", req).await?["code"],
            "INVALID_CURSOR"
        );
    }
    let last = post(&s, token, "sessions/read", json!({"id":id,"cursor":cursor})).await?;
    assert_eq!(last["complete"], true);
    assert_eq!(last["next_cursor"], Value::Null);
    let pool = sqlx::PgPool::connect(&url).await?;
    sqlx::query("DELETE FROM fragments").execute(&pool).await?;
    let q = json!({"query":"needle"});
    assert_eq!(
        post(&s, token, "search", q.clone()).await?["items"],
        json!([])
    );
    admin(&url, &["reindex"])?;
    for (path, end) in [("search", 158), ("grep", 157)] {
        let reply = post(&s, token, path, q.clone()).await?;
        let hit = &reply["items"][0];
        assert_eq!(hit["start"], "151");
        assert_eq!(hit["end"], end.to_string());
        assert_eq!(hit["excerpt_start"], "51");
        assert_eq!(hit["excerpt_end"], (end + 100).to_string());
        assert_eq!(hit["excerpt"], &text[51..end + 100]);
    }
    let mut second = block(0, b"needle\n");
    let pos = second
        .windows(3)
        .position(|w| w == b"abc")
        .ok_or("fixture")?;
    second[pos..pos + 3].copy_from_slice(b"def");
    client()?
        .post(format!("{}/sync/append", s.1))
        .bearer_auth(token)
        .header("content-type", "application/octet-stream")
        .body(second)
        .send()
        .await?
        .error_for_status()?;
    for path in ["sessions/list", "search", "grep"] {
        let mut req = json!({"limit":1});
        if path != "sessions/list" {
            req["query"] = json!("needle");
        }
        let page = post(&s, token, path, req.clone()).await?;
        assert_eq!(page["complete"], false);
        req["cursor"] = page["next_cursor"].clone();
        let other = post(&s, token, path, req).await?;
        assert_eq!(other["complete"], true);
        assert!(other["items"][0]["id"].is_string());
        assert_ne!(page["items"][0]["id"], other["items"][0]["id"]);
    }
    let max = post(&s, token, "search", json!({"query":"x".repeat(4096)})).await?;
    assert_eq!(max["complete"], true);
    Ok(())
}
