use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::{Duration, Instant},
};

#[test]
fn service_address_and_key_scopes() {
    for rejected in [
        "",
        "http://example.com",
        "http://localhost.example.com",
        "http://127.0.0.1@evil.com",
        "http://[::2]",
        "http://[127.0.0.1]",
        "http://127.0.0.1:0",
        "https://example.com:99999",
        "https://example.com?token=test",
        "https://example.com/#test",
        "https://example.com\\other",
        "https://foo:bar@example.com",
        "https://example.com/\r\n",
        "https://example.com/../other",
        "https://example.com/%2e%2e",
        "https://example.com//other",
    ] {
        assert!(validate_cloud(rejected).is_err(), "{rejected}");
        assert!(validate(rejected, "chat").is_err());
    }
    for local in [
        "http://127.0.0.1:11434/v1",
        "http://localhost",
        "http://[::1]:8080/translate",
    ] {
        assert!(Endpoint::parse(local).unwrap().local);
    }
    assert!(validate("https://example.com/v1", "").is_err());
    let id = |addr, name| credentials::target(&Endpoint::chat(addr, name).unwrap(), name);
    let default = id("https://example.com", "chat");
    assert_eq!(
        default,
        id("https://EXAMPLE.COM:443/v1/chat/completions/", "chat")
    );
    assert_ne!(default, id("https://example.com", "CHAT"));
    assert_ne!(default, id("https://example.com/V1", "chat"));
    assert_ne!(default, id("https://example.com:9443", "chat"));
    assert_ne!(id("http://localhost", "m"), id("https://localhost", "m"));
}

#[test]
fn explicit_end_without_text_is_distinct_from_invalid_data() {
    for (data, expected) in [
        ("data: [DONE]\n\n", "模型未返回文字"),
        (
            r#"{"choices":[{"message":{"content":"  "},"finish_reason":"stop"}]}"#,
            "模型未返回文字",
        ),
        ("data: {bad}\n\n", FAILED),
        ("", FAILED),
    ] {
        let mut parser = response::Answer::default();
        let mut emit = |part: &str| assert!(part.trim().is_empty());
        let result = parser
            .feed(data.as_bytes(), &mut emit)
            .and_then(|_| parser.finish(&mut emit));
        assert_eq!(result, Err(expected));
    }
}

#[test]
fn partial_utf8_comments_and_truncated_streams() {
    let frame = ": test\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"回答🙂\"}}]}\r\n\r\n";
    for tail in [
        "data: [DONE]\n\n",
        "data: [DONE]",
        "",
        "data: {\"error\":\"private\"}\n\n",
    ] {
        let mut parser = response::Answer::default();
        let mut text = String::new();
        let mut add = |part: &str| text.push_str(part);
        let status = (frame.to_owned() + tail)
            .bytes()
            .try_for_each(|b| parser.feed(&[b], &mut add).map(|_| ()))
            .and_then(|_| parser.finish(&mut add));
        assert_eq!(text, "回答🙂");
        assert_eq!(status.is_ok(), tail.contains("[DONE]"));
        assert!(!status.err().unwrap_or_default().contains("private"));
    }
}

// The tests only talk to an ephemeral loopback socket. Neither the real
// credential store nor a configured service participates.
fn server(
    action: impl FnOnce(&mut TcpStream, &str, Value) + Send + 'static,
) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let join = thread::spawn(move || {
        let start = Instant::now();
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no request");
            thread::sleep(Duration::from_millis(5));
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut head).unwrap(), 0);
        }
        let head = head.to_ascii_lowercase();
        let len = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap();
        let mut body = vec![0; len.parse().unwrap()];
        reader.read_exact(&mut body).unwrap();
        action(&mut socket, &head, serde_json::from_slice(&body).unwrap());
    });
    (addr, join)
}

#[test]
fn payment_required_has_an_actionable_message_without_echoing_the_body() {
    let (url, join) = server(|socket, _, _| {
        write!(
            socket,
            "HTTP/1.1 402 Payment Required\r\nConnection: close\r\n\r\nprivate"
        )
        .unwrap();
    });
    let err = stream(
        &url,
        "local",
        &[("user", "test")],
        &AtomicBool::new(false),
        |_| panic!(),
    )
    .unwrap_err();
    join.join().unwrap();
    assert!(err.contains("402") && err.contains("余额不足") && !err.contains("private"));
}

#[test]
fn chat_posts_explicit_messages_and_accepts_both_formats() {
    let cancel = AtomicBool::new(false);
    for streaming in [true, false] {
        let (url, join) = server(move |socket, head, body| {
            assert!(head.starts_with("post /v1/chat/completions "));
            assert!(head.contains("authorization: bearer example-token"));
            assert_eq!(
                body,
                json!({"stream":true,"model":"local","messages":[{"role":"user","content":"你好"}]})
            );
            let answer = if streaming {
                "data: {\"choices\":[{\"delta\":{\"content\":\"早\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"安\"}}]}\n\ndata: [DONE]\n\n"
            } else {
                "{\"choices\":[{\"message\":{\"content\":\"早安\"}}]}"
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{answer}"
            )
            .unwrap();
        });
        let mut text = String::new();
        let addr = Endpoint::chat(&url, "local").unwrap();
        let status = request_chat(
            &addr,
            "local",
            &[("user", "你好")],
            &cancel,
            "example-token",
            |delta| text.push_str(delta),
        );
        join.join().unwrap();
        status.unwrap();
        assert_eq!(text, "早安");
    }
}

#[test]
fn first_delta_visible_before_server_finishes() {
    let (tx, rx) = std::sync::mpsc::channel();
    let (url, join) = server(move |socket, head, _| {
        assert!(!head.contains("authorization:"));
        let first = r#"{"choices":[{"delta":{"content":"甲"}}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {first}\r\n\r\n").unwrap();
        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let last = r#"{"choices":[{"delta":{"content":"乙"},"finish_reason":"stop"}]}"#;
        write!(socket, "data: {last}\n\n").unwrap();
    });
    let addr = Endpoint::chat(&url, "local").unwrap();
    let mut text = String::new();
    let status = request_chat(
        &addr,
        "local",
        &[("user", "示例")],
        &AtomicBool::new(false),
        "",
        |delta| {
            if text.is_empty() {
                tx.send(()).unwrap();
            }
            text.push_str(delta);
        },
    );
    join.join().unwrap();
    assert_eq!(status, Ok(()));
    assert_eq!(text, "甲乙");
}

#[test]
fn cancellation_inside_batch_discards_other_deltas() {
    let cancel = AtomicBool::new(false);
    let (url, join) = server(move |socket, _, _| {
        let part = r#"{"choices":[{"delta":{"content":"X"}}]}"#;
        // write! can issue a separate send for each interpolation. The client
        // cancels on X and may reset that socket before the later sends.
        // Stage this tiny batch first and require the entire write to succeed.
        let batch = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {part}\n\ndata: {part}\n\ndata: [DONE]\n\n"
        );
        socket.write_all(batch.as_bytes()).unwrap();
    });
    let addr = Endpoint::chat(&url, "local").unwrap();
    let mut text = String::new();
    let status = request_chat(&addr, "local", &[("user", "示例")], &cancel, "", |delta| {
        text.push_str(delta);
        cancel.store(true, Ordering::Release);
    });
    join.join().unwrap();
    assert_eq!(status, Err(STOPPED));
    assert_eq!(text, "X");
}

#[test]
fn translate_never_sends_bearer_or_follows_redirect() {
    let cancel = AtomicBool::new(false);
    for status in [200, 302, 429] {
        let (url, join) = server(move |socket, head, body| {
            assert!(head.starts_with("post /translate "));
            assert!(!head.contains("authorization:"));
            assert_eq!(
                body,
                json!({"q":"hi","format":"text","source":"en","target":"zh"})
            );
            write!(socket,"HTTP/1.1 {status} test\r\nLocation: /other\r\nConnection: close\r\n\r\n{{\"translatedText\":\"你好\"}}").unwrap();
        });
        let result = translate(&(url + "/translate"), "hi", "en", "zh", &cancel);
        join.join().unwrap();
        match status {
            200 => assert_eq!(result.unwrap(), "你好"),
            302 => assert!(result.unwrap_err().contains("重定向")),
            _ => assert!(result.unwrap_err().contains("限流")),
        }
    }
}

#[test]
fn interrupted_and_timed_out_requests_can_be_retried_without_prior_output() {
    let cancel = AtomicBool::new(false);
    for (status, tail, expected) in [
        (200, "", "提前结束"),
        (408, "", "超时"),
        (504, "", "超时"),
        (200, "data: [DONE]\n\n", ""),
    ] {
        let (url, join) = server(move |socket, _, body| {
            assert_eq!(body["messages"], json!([{"role":"user","content":"重试"}]));
            let chunk = r#"{"choices":[{"delta":{"content":"回答"}}]}"#;
            let response = format!(
                "HTTP/1.1 {status} test\r\nConnection: close\r\n\r\ndata: {chunk}\n\n{tail}"
            );
            socket.write_all(response.as_bytes()).unwrap();
        });
        let mut text = String::new();
        let result = stream(&url, "test", &[("user", "重试")], &cancel, |part| {
            text.push_str(part)
        });
        join.join().unwrap();
        if expected.is_empty() {
            result.unwrap();
        } else {
            assert!(result.unwrap_err().contains(expected));
        }
        assert_eq!(text, if status == 200 { "回答" } else { "" });
    }
}

#[test]
fn absent_key_stops_before_a_remote_request() {
    let cancel = AtomicBool::new(false);
    let url = "https://example.invalid/v1";
    let missing = stream(url, "sample", &[("user", "示例")], &cancel, |_| panic!());
    assert!(missing.unwrap_err().contains("密钥"));
    assert!(
        baidu("100001", "hi", "en", "zh", &cancel)
            .unwrap_err()
            .contains("密钥")
    );
    save_baidu_key("100001", "test-secret").unwrap();
    assert!(has_baidu_key("100001").unwrap());
    assert!(!has_baidu_key("100002").unwrap());
    assert!(!has_key(url, "sample").unwrap());
    save_baidu_key("100001", "").unwrap();
    assert!(!has_baidu_key("100001").unwrap());
}

#[test]
fn cancellation_interrupts_pending_read_and_suppresses_late_results() {
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let flag = cancel.clone();
    let (url, join) = server(move |socket, _, _| {
        write!(
            socket,
            "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\npartial"
        )
        .unwrap();
        thread::sleep(Duration::from_millis(100));
        flag.store(true, Ordering::Release);
        let mut byte = [0];
        match socket.read(&mut byte) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) => {}
            other => panic!("socket still open after cancellation: {other:?}"),
        }
    });
    let now = Instant::now();
    assert_eq!(translate(&url, "hi", "en", "zh", &cancel), Err(STOPPED));
    assert!(now.elapsed() < Duration::from_secs(2));
    join.join().unwrap();
    assert_eq!(stream("", "", &[], &cancel, |_| panic!()), Err(STOPPED));
}
