//! Prova contro il demone vero, su una macchina reale o simulata.
//! `cargo test -p rog-control-gui --test real_daemon -- --ignored`

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::driver::Session;
use gpui_kit::{HeadlessAppContext, px, size};
use rog_control_gui::{Assets, Desktop, Socket};

#[test]
#[ignore = "richiede il demone in esecuzione"]
fn home_shows_the_running_daemon() {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_kit::platform::current_platform(true).text_system(),
        Arc::new(Assets),
        gpui_kit::platform::current_headless_renderer,
    );
    cx.allow_parking();
    cx.update(rog_control_gui::init);
    cx.update(|cx| {
        rog_control_gui::open(
            Socket::default(),
            Desktop::system(),
            size(px(1280.), px(1330.)),
            cx,
        )
    });
    cx.run_until_parked();
    let window = cx.update(|cx| cx.windows().last().copied()).unwrap();
    let mut session = Session::new();
    session.add_window(window);
    let mut run = |line: &str| {
        let reply = cx.update(|cx| session.execute(line, cx)).unwrap();
        cx.advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        serde_json::from_str::<serde_json::Value>(&reply).unwrap()
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    while run("find id:temperature")["count"] != 1 {
        assert!(Instant::now() < deadline, "la Home non è comparsa");
        std::thread::sleep(Duration::from_millis(50));
    }
    for _ in 0..60 {
        run("frame");
    }
    if let Ok(path) = std::env::var("ROG_SCREENSHOT") {
        let reply = run(&format!("screenshot '{path}'"));
        assert_eq!(reply["ok"], true, "{reply}");
    }
}
