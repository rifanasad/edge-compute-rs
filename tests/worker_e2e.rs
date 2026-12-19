use edge_compute::provider;
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::Duration;
use tokio::sync::watch;

// These tests share the worker's default state directory and therefore must
// not run concurrently while exercising the durable result outbox.
static TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn read_request(stream: &mut TcpStream) -> (String, String, String, Vec<u8>) {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    let header_end = loop {
        let count = stream.read(&mut buffer).expect("read request");
        assert!(count > 0, "connection closed before request headers");
        bytes.extend_from_slice(&buffer[..count]);
        if let Some(index) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            break index;
        }
        assert!(bytes.len() < 64 * 1024, "request headers too large");
    };

    let headers = String::from_utf8_lossy(&bytes[..header_end]);
    let mut lines = headers.lines();
    let mut request_line = lines.next().expect("request line").split_whitespace();
    let method = request_line.next().expect("method").to_owned();
    let target = request_line.next().expect("request target").to_owned();
    let mut content_length = 0usize;
    let mut authorization = String::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().expect("content length");
            }
            if name.eq_ignore_ascii_case("authorization") {
                authorization = value.trim().to_owned();
            }
        }
    }

    let body_start = header_end + 4;
    let expected = body_start + content_length;
    while bytes.len() < expected {
        let count = stream.read(&mut buffer).expect("read request body");
        assert!(count > 0, "connection closed before request body completed");
        bytes.extend_from_slice(&buffer[..count]);
    }

    (
        method,
        target,
        authorization,
        bytes[body_start..expected].to_vec(),
    )
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .expect("write response");
    stream.flush().expect("flush response");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_registers_executes_and_reports_a_cpu_task() {
    let _guard = TEST_LOCK.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock controller");
    let address = listener.local_addr().expect("controller address");
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let server = thread::spawn(move || {
        for sequence in 0..4 {
            let (mut stream, _) = listener.accept().expect("accept worker connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("set socket timeout");
            let (method, target, authorization, body) = read_request(&mut stream);
            assert_eq!(authorization, "Bearer e2e-test-token");

            match sequence {
                0 => {
                    assert_eq!(method, "POST");
                    assert_eq!(target, "/v1/worker/register");
                    let registration: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(registration["supported_tasks"][0], "matmul_f32");
                    respond(
                        &mut stream,
                        "200 OK",
                        r#"{"worker_id":"e2e-worker","poll_interval_ms":500}"#,
                    );
                }
                1 => {
                    assert_eq!(method, "POST");
                    assert_eq!(target, "/v1/worker/heartbeat");
                    respond(&mut stream, "200 OK", "{}");
                }
                2 => {
                    assert_eq!(method, "GET");
                    assert!(target.starts_with("/v1/worker/tasks/next?worker_id=e2e-worker"));
                    respond(
                        &mut stream,
                        "200 OK",
                        r#"{"id":"task-e2e","kind":"matmul_f32","payload":{"n":2,"a":[1,2,3,4],"b":[5,6,7,8],"backend":"cpu"}}"#,
                    );
                }
                3 => {
                    assert_eq!(method, "POST");
                    assert_eq!(target, "/v1/worker/tasks/task-e2e/result");
                    let result: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(result["worker_id"], "e2e-worker");
                    assert_eq!(result["task_id"], "task-e2e");
                    assert_eq!(result["status"], "completed");
                    assert_eq!(result["backend"], "cpu");
                    assert_eq!(
                        result["output"]["values"],
                        serde_json::json!([19.0, 22.0, 43.0, 50.0])
                    );
                    respond(&mut stream, "200 OK", "{}");
                    let _ = shutdown_tx.send(true);
                }
                _ => unreachable!(),
            }
        }
    });

    let controller = format!("http://{address}");
    let result = tokio::time::timeout(
        Duration::from_secs(15),
        provider::run(&controller, "e2e-test-token", 8.0, 0, 500, shutdown_rx),
    )
    .await
    .expect("worker should stop after the controller reports the result");

    result.expect("worker session should complete without error");
    server
        .join()
        .expect("mock controller thread should complete");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_retries_a_persisted_result_after_transient_controller_failure() {
    let _guard = TEST_LOCK.lock().await;
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock controller");
    let address = listener.local_addr().expect("controller address");
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let task_id = format!("task-retry-{}", uuid::Uuid::new_v4());
    let task_body = serde_json::json!({
        "id": task_id,
        "kind": "matmul_f32",
        "payload": {
            "n": 2,
            "a": [1, 2, 3, 4],
            "b": [5, 6, 7, 8],
            "backend": "cpu"
        }
    })
    .to_string();

    let server = thread::spawn(move || {
        let mut first_result: Option<Value> = None;

        for sequence in 0..7 {
            let (mut stream, _) = listener.accept().expect("accept worker connection");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .expect("set socket timeout");
            let (method, target, authorization, body) = read_request(&mut stream);
            assert_eq!(authorization, "Bearer retry-test-token");

            match sequence {
                0 | 4 => {
                    assert_eq!(method, "POST");
                    assert_eq!(target, "/v1/worker/register");
                    respond(
                        &mut stream,
                        "200 OK",
                        r#"{"worker_id":"retry-worker","poll_interval_ms":500}"#,
                    );
                }
                1 | 5 => {
                    assert_eq!(method, "POST");
                    assert_eq!(target, "/v1/worker/heartbeat");
                    respond(&mut stream, "200 OK", "{}");
                }
                2 => {
                    assert_eq!(method, "GET");
                    assert!(target.starts_with("/v1/worker/tasks/next?worker_id=retry-worker"));
                    respond(&mut stream, "200 OK", &task_body);
                }
                3 => {
                    assert_eq!(method, "POST");
                    assert!(target.starts_with("/v1/worker/tasks/task-retry-"));
                    let result: Value = serde_json::from_slice(&body).expect("decode first result");
                    assert_eq!(result["status"], "completed");
                    assert_eq!(
                        result["output"]["values"],
                        serde_json::json!([19.0, 22.0, 43.0, 50.0])
                    );
                    first_result = Some(result);
                    respond(&mut stream, "503 Service Unavailable", r#"{"retry":true}"#);
                }
                6 => {
                    assert_eq!(method, "POST");
                    assert!(target.starts_with("/v1/worker/tasks/task-retry-"));
                    let retried: Value =
                        serde_json::from_slice(&body).expect("decode retried result");
                    assert_eq!(
                        Some(retried),
                        first_result,
                        "retry must deliver the exact persisted result without recomputing it"
                    );
                    respond(&mut stream, "200 OK", r#"{"accepted":true}"#);
                    let _ = shutdown_tx.send(true);
                }
                _ => unreachable!(),
            }
        }
    });

    let controller = format!("http://{address}");
    let result = tokio::time::timeout(
        Duration::from_secs(15),
        provider::run(&controller, "retry-test-token", 8.0, 0, 500, shutdown_rx),
    )
    .await
    .expect("worker should reconnect and deliver its pending result");

    result.expect("worker session should complete after retry acknowledgement");
    server
        .join()
        .expect("mock controller thread should complete");
}
