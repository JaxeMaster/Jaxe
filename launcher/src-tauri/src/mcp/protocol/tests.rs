use super::*;

fn read(text: &str) -> Result<Message, Box<Bad>> {
    Message::read(serde_json::from_str(text).unwrap())
}

fn request(text: &str) -> Request {
    match read(text) {
        Ok(Message::Request(request)) => request,
        other => panic!("{other:?}"),
    }
}

/// A request with this in `_meta`.
fn with_meta(meta: Value) -> Request {
    let message =
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": { "_meta": meta } });
    request(&message.to_string())
}

#[test]
fn a_message_is_told_from_what_is_none() {
    assert!(matches!(
        read(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        Ok(Message::Notification { .. })
    ));
    assert_eq!(
        read(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#),
        Ok(Message::Answer)
    );
    assert_eq!(
        request(r#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#).id,
        Id("a".into())
    );
    for (wrong, id, code) in [
        ("1", None, -32600),
        ("[]", None, -32600),
        ("{}", None, -32600),
        (r#"{"id":1,"method":"ping"}"#, Some(1), -32600),
        (
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
            Some(1),
            -32600,
        ),
        (r#"{"jsonrpc":"2.0","id":1}"#, Some(1), -32600),
        (r#"{"jsonrpc":"2.0","id":1,"method":2}"#, Some(1), -32600),
        (
            r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
            None,
            -32600,
        ),
        (
            r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#,
            None,
            -32600,
        ),
        (r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#, None, -32600),
        (
            r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":[1]}"#,
            Some(1),
            -32602,
        ),
    ] {
        let bad = read(wrong).unwrap_err();
        assert_eq!(bad.id, id.map(|id: i32| Id(id.into())), "{wrong}");
        assert_eq!(bad.error.code, code, "{wrong}");
    }
}

#[test]
fn what_is_not_json_is_not_repeated() {
    assert_eq!(decode(b"\xef\xbb\xbf{\"a\":1}\r"), Ok(json!({ "a": 1 })));
    for wrong in [
        &b"{\"key\":\"jxt_secret"[..],
        b"jxt_secret",
        b"\xff\xfe{\0}\0",
        b"{\"a\":1}{\"b\":2}",
    ] {
        let error = decode(wrong).unwrap_err();
        assert_eq!(error.code, -32700);
        assert!(!error.message.contains("jxt"), "{}", error.message);
    }
    let deep = "[".repeat(100_000);
    assert_eq!(decode(deep.as_bytes()).unwrap_err().code, -32700);
}

#[test]
fn a_request_names_its_version_or_belongs_to_a_session() {
    let modern = json!({ META_VERSION: "2026-07-28", META_CAPABILITIES: {} });
    let session = Some(Version::V2025_06_18);
    assert_eq!(
        with_meta(modern.clone()).version(None),
        Ok(Version::V2026_07_28)
    );
    assert_eq!(with_meta(modern).version(session), Ok(Version::V2026_07_28));
    let progress = json!({ "progressToken": 1 });
    assert_eq!(
        with_meta(progress.clone()).version(session),
        Ok(Version::V2025_06_18)
    );
    assert_eq!(with_meta(progress).version(None).unwrap_err().code, -32602);

    let other = with_meta(json!({ META_VERSION: "2099-01-01", META_CAPABILITIES: {} }));
    let error = other.version(session).unwrap_err();
    assert_eq!(error.code, -32022);
    let data = json!({ "supported": ["2026-07-28"], "requested": "2099-01-01" });
    assert_eq!(error.data, Some(data));
    for incomplete in [
        json!({ META_VERSION: "2026-07-28" }),
        json!({ META_VERSION: "2026-07-28", META_CAPABILITIES: 1 }),
        json!({ META_VERSION: 2026, META_CAPABILITIES: {} }),
    ] {
        assert_eq!(
            with_meta(incomplete).version(session).unwrap_err().code,
            -32602
        );
    }
}

#[test]
fn a_session_gets_the_version_it_asks_for_or_the_newest() {
    for (wanted, settled) in [
        ("2024-11-05", "2024-11-05"),
        ("2025-03-26", "2025-03-26"),
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
        ("1.0", "2025-11-25"),
    ] {
        let message = json!({
            "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "protocolVersion": wanted },
        });
        let (version, result) = request(&message.to_string()).initialize("Hello").unwrap();
        assert_eq!(
            (version.name(), &result["protocolVersion"]),
            (settled, &settled.into())
        );
        assert_eq!(result["serverInfo"]["name"], "jaxe");
        assert_eq!(result["capabilities"], json!({ "tools": {} }));
    }
    let without = request(r#"{"jsonrpc":"2.0","id":0,"method":"initialize"}"#);
    assert_eq!(without.initialize("").unwrap_err().code, -32602);
}

#[test]
fn an_error_without_a_request_has_the_id_its_version_wants() {
    let id = |version| refusal(None, Error::parse("x"), version).get("id").cloned();
    assert_eq!(id(None), None);
    assert_eq!(id(Some(Version::V2025_11_25)), None);
    assert_eq!(id(Some(Version::V2025_06_18)), Some(Value::Null));
}
