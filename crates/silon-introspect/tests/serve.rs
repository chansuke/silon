//! `serve` takes its address from the environment. Each case runs in a
//! process of its own, as the environment belongs to the whole process.

use std::net::TcpListener;
use std::process::Command;

use silon_introspect::{ADDR_VAR, IntrospectionRegistry, serve};

/// What `serve` reports with `addr` in the environment.
fn report(addr: &str) -> String {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "serve_in_this_process",
            "--ignored",
            "--nocapture",
        ])
        .env(ADDR_VAR, addr)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    String::from_utf8(output.stderr).unwrap()
}

#[test]
#[ignore = "run by the other tests, with an address in the environment"]
fn serve_in_this_process() {
    serve(IntrospectionRegistry::default());
}

#[test]
fn the_address_in_the_environment_is_served() {
    // Port 0 stands for any free one.
    let report = report("127.0.0.1:0");
    assert!(
        report.contains("introspection server listening on http://127.0.0.1:0"),
        "{report}"
    );
}

#[test]
fn an_address_that_cannot_be_served_is_reported() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap().to_string();
    let in_use = report(&addr);
    assert!(
        in_use.contains(&format!("failed to start: cannot serve on {addr}: ")),
        "{in_use}"
    );

    let public = report("0.0.0.0:0");
    assert!(public.contains("not a loopback address"), "{public}");
}
