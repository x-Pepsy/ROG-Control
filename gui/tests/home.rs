mod common;

use common::{Daemon, Gui, desktop, laptop};

#[test]
fn laptop_home_reads_and_controls_the_hardware() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(200);
    gui.shot("portatile");
    assert_eq!(
        daemon.commands(),
        [""; 0],
        "aprire la finestra non cambia nulla"
    );

    gui.run("click id:silent");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_operating_mode","mode":"silent"}"#]
    );
    gui.run("click id:boost");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_cpu_boost","value":false}"#]
    );

    // Un rifiuto del demone lascia attiva la modalità precedente.
    gui.run("click id:manual");
    assert_eq!(daemon.commands().len(), 1);
    gui.settle();
    gui.shot("portatile-errore");
    // Una conferma, che poi sparisce da sola, e un errore che resta.
    assert_eq!(gui.count("id:close"), 3);
    gui.wait(12);
    gui.settle();
    assert_eq!(gui.count("id:close"), 1);
}

#[test]
fn whole_page_with_sliders_and_charts() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 1330.);
    gui.wait(200);
    gui.shot("portatile-intera");

    // Il cursore manda un solo comando, al rilascio.
    let slider = gui.run("find role:slider \"label:Luminosità schermo\"");
    let bounds = &slider["elements"][0]["bounds"];
    let at = |fraction: f64| {
        let x = bounds["x"].as_f64().unwrap() + bounds["width"].as_f64().unwrap() * fraction;
        let y = bounds["y"].as_f64().unwrap() + bounds["height"].as_f64().unwrap() / 2.;
        format!("{x:.0} {y:.0}")
    };
    gui.run(&format!("drag {} {}", at(0.65), at(0.3)));
    let sent = daemon.commands();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("set_display_brightness"), "{sent:?}");

    gui.run("click role:tab label:Ventole");
    let chart = gui.run("find id:ventole");
    let bounds = &chart["elements"][0]["bounds"];
    let middle = |start: &str, len: &str| {
        bounds[start].as_f64().unwrap() + bounds[len].as_f64().unwrap() / 2.
    };
    gui.run(&format!(
        "move {} {}",
        middle("x", "width"),
        middle("y", "height")
    ));
    gui.settle();
    gui.shot("grafico-ventole");
}

#[test]
fn desktop_home_hides_what_is_missing() {
    let daemon = Daemon::new(desktop());
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(60);
    gui.shot("desktop");
    assert_eq!(gui.count("id:overdrive"), 0);
    assert_eq!(gui.count("id:boost"), 1);
}

#[test]
fn small_window_and_sleeping_gpu() {
    let mut state = laptop();
    state.nvidia = None;
    state.gpu.nvidia_power = "suspended".into();
    state.gpu.pending_reboot = true;
    state.ac_online = false;
    let mut gui = Gui::open(&Daemon::new(state), 1040., 1700.);
    gui.wait(30);
    gui.shot("compatta");
}

#[test]
fn losing_the_daemon_keeps_the_last_data_and_recovers() {
    let daemon = Daemon::new(laptop()).offline(Some("Il servizio non è in esecuzione."));
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(2);
    gui.shot("demone-assente");
    assert_eq!(gui.count("id:riprova"), 1);

    let daemon = daemon.offline(None);
    gui.run("click id:riprova");
    gui.wait(2);
    assert_eq!(gui.count("id:riprova"), 0);

    daemon.offline(Some("Il demone non risponde."));
    gui.wait(6);
    assert_eq!(gui.count("id:silent"), 1);
    gui.shot("demone-perso");
}
