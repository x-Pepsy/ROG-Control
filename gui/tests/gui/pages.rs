use rog_control::protocol::ValueRange;

use crate::common::{Daemon, Gui, desktop, laptop};

#[test]
fn fan_curve_is_dragged_then_applied() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 900.);
    gui.wait(200);
    gui.page("Ventole");
    gui.shot("ventole");

    // Terzo punto: 54 °C e 45%. Si porta a circa 58 °C e 55%.
    let [x, y, w, h] = gui.bounds("id:curva");
    let at = |temp: f64, percent: f64| {
        let x = x + w * (temp - 20.) / 80.;
        format!("{x:.0} {:.0}", y + h * (1. - percent / 100.))
    };
    gui.run(&format!("drag {} {}", at(54., 45.), at(58., 55.)));
    assert_eq!(daemon.commands(), [""; 0], "trascinare non applica nulla");
    gui.wait(4);
    gui.settle();
    gui.shot("ventole-modificata");
    gui.run("click id:applica");
    let sent = daemon.commands();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains(r#"{"temp":58,"pwm":140}"#), "{sent:?}");
    assert_eq!(
        gui.count("id:annulla"),
        0,
        "la curva applicata è quella nuova"
    );

    gui.run("click id:automatica");
    assert!(daemon.commands()[0].ends_with(r#""enabled":false}"#));
}

#[test]
fn desktop_fans_have_four_points_and_a_floor() {
    let daemon = Daemon::new(desktop());
    let mut gui = Gui::open(&daemon, 1040., 900.);
    gui.wait(60);
    gui.page("Ventole");
    gui.run("click \"label:Punto 1\"");
    gui.run("key down");
    gui.run("click id:curva-silenziosa");
    gui.settle();
    gui.shot("ventole-desktop");
    gui.run("click id:applica");
    let sent = daemon.commands();
    // Nessun punto scende sotto il 20%.
    assert!(sent[0].contains(r#"{"temp":40,"pwm":51}"#), "{sent:?}");
}

#[test]
fn power_limits_stay_ordered_and_fill_a_manual_profile() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 1080.);
    gui.wait(10);
    gui.page("Prestazioni");
    gui.shot("prestazioni-automatiche");
    gui.run("click id:limiti-cpu");
    gui.run("click id:limiti-gpu");
    gui.settle();
    assert_eq!(daemon.commands(), [""; 0], "accendere non applica nulla");

    // Il picco scende sotto gli altri due, che lo seguono.
    gui.slide("Picco (FPPT)", 1., 0.33);
    gui.run("click id:applica-cpu");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_ppt","limits":{"spl":60,"sppt":60,"fppt":60}}"#]
    );
    gui.slide("Processore grafico", 0., 0.5);
    gui.run("click id:applica-frequenze");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_gpu_offsets","offsets":{"base":100,"memory":0}}"#]
    );
    gui.run("scroll 800 600 0 -2000");
    gui.settle();
    gui.run("click id:battery");
    let saved = daemon.commands();
    assert!(saved[0].contains(r#""source":"battery""#), "{saved:?}");
    // La curva automatica della GPU non entra nel profilo.
    assert!(saved[0].contains(r#""fans":[{"fan":1,"#) && !saved[0].contains(r#""fan":2"#));
    gui.wait(12);
    gui.settle();
    gui.shot("prestazioni-profili");
    gui.run("scroll 800 600 0 2000");
    gui.settle();
    gui.shot("prestazioni");

    gui.run("click id:limiti-cpu");
    assert_eq!(daemon.commands(), [r#"{"cmd":"set_ppt","limits":null}"#]);
    assert_eq!(gui.count("id:applica-cpu"), 0, "tornano automatici");
}

#[test]
fn missing_peak_limit_follows_the_previous_one() {
    let mut state = laptop();
    state.limits.fppt_supported = false;
    state.limits.ppt_fppt = ValueRange::default();
    let daemon = Daemon::new(state);
    let mut gui = Gui::open(&daemon, 1280., 1000.);
    gui.wait(4);
    gui.page("Prestazioni");
    gui.run("click id:limiti-cpu");
    gui.settle();
    assert_eq!(gui.count("role:slider \"label:Picco (FPPT)\""), 0);
    gui.run("click id:applica-cpu");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_ppt","limits":{"spl":90,"sppt":100,"fppt":100}}"#]
    );
}

#[test]
fn desktop_gpu_power_goes_back_to_factory() {
    let daemon = Daemon::new(desktop());
    let mut gui = Gui::open(&daemon, 1040., 1000.);
    gui.wait(10);
    gui.page("Prestazioni");
    gui.shot("prestazioni-desktop");
    assert_eq!(gui.count("id:limiti-cpu"), 0);
    gui.slide("Limite di potenza", 35. / 65., 1.);
    gui.run("click id:applica-frequenze");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_gpu_power_limit","watts":190}"#]
    );
    gui.run("click id:ripristina-frequenze");
    let sent = daemon.commands();
    assert!(sent[1].contains(r#""watts":null"#), "{sent:?}");
}

#[test]
fn gpu_mode_asks_before_a_reboot() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(200);
    gui.page("GPU e schermo");
    gui.shot("gpu");

    gui.run("click id:eco");
    gui.settle();
    gui.shot("gpu-conferma");
    assert_eq!(daemon.commands(), [""; 0], "prima serve una conferma");
    gui.run("click \"label:Annulla\"");
    gui.settle();
    assert_eq!(daemon.commands(), [""; 0]);
    gui.run("click id:eco");
    gui.settle();
    gui.run("click \"label:Passa a Eco\"");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_gpu_mode","mode":"eco"}"#]
    );
}

#[test]
fn hybrid_modes_switch_at_once_and_the_screen_follows_power() {
    let mut state = laptop();
    state.ac_online = false;
    let daemon = Daemon::new(state);
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(4);
    gui.page("GPU e schermo");
    gui.run("click id:optimized");
    assert_eq!(daemon.commands().len(), 1);

    assert_eq!(gui.calls(), [""; 0], "di suo lo schermo non cambia");
    gui.run("click id:risparmio-schermo");
    assert_eq!(
        gui.calls(),
        ["xrandr --output eDP-1 --mode 2560x1440 --rate 60.01"]
    );
    gui.run("click \"label:120 Hz\"");
    assert_eq!(
        gui.calls(),
        ["xrandr --output eDP-1 --mode 2560x1440 --rate 120.00"]
    );
}

#[test]
fn desktop_gpu_page_has_no_laptop_controls() {
    let mut gui = Gui::open(&Daemon::new(desktop()), 1040., 860.);
    gui.wait(120);
    gui.page("GPU e schermo");
    gui.shot("gpu-desktop");
    assert_eq!(gui.count("id:eco"), 0);
    assert_eq!(gui.count("id:risparmio-schermo"), 0);
}

#[test]
fn charge_limit_from_switch_presets_and_slider() {
    let mut state = laptop();
    state.battery.as_mut().unwrap().charge_limit = Some(83);
    let daemon = Daemon::new(state);
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(200);
    gui.page("Batteria");
    gui.run("click id:limita-carica");
    gui.run("click \"label:60%\"");
    gui.slide("Ferma la ricarica al", 0.5, 0.75);
    let sent = daemon.commands();
    let limit = |v| format!(r#"{{"cmd":"set_charge_limit","value":{v}}}"#);
    assert_eq!(sent, [limit(100), limit(60), limit(80)]);
    gui.wait(12);
    gui.settle();
    gui.shot("batteria");
}

#[test]
fn aura_effect_is_prepared_then_applied() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 900.);
    gui.wait(4);
    gui.page("Illuminazione");
    gui.shot("illuminazione");
    gui.run("click \"label:Arcobaleno\"");
    gui.run("click \"label:Veloce\"");
    gui.run("click \"label:Sinistra\"");
    gui.wait(2);
    gui.shot("illuminazione-arcobaleno");
    assert_eq!(daemon.commands(), [""; 0]);
    gui.run("click id:applica-aura");
    let sent = daemon.commands();
    assert!(sent[0].contains(r#""mode":3"#), "{sent:?}");
    assert!(sent[0].contains(r#""speed":2,"direction":1"#), "{sent:?}");
    gui.run("click \"label:Spenta\"");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_kbd_brightness","value":0}"#]
    );
}

#[test]
fn board_lighting_offers_only_what_it_accepts() {
    let daemon = Daemon::new(desktop());
    let mut gui = Gui::open(&daemon, 1040., 860.);
    gui.wait(4);
    gui.page("Illuminazione");
    gui.run("click \"label:Cometa\"");
    gui.wait(1);
    gui.shot("illuminazione-desktop");
    assert_eq!(gui.count("\"label:Laser\""), 0);
    assert_eq!(gui.count("\"label:Veloce\""), 0);
    gui.run("click id:applica-aura");
    assert!(daemon.commands()[0].contains(r#""mode":11"#));
    gui.run("click id:spegni-led");
    let sent = daemon.commands();
    assert!(
        sent[0].contains(r#""mode":0,"colour1":[0,0,0]"#),
        "{sent:?}"
    );
}

#[test]
fn system_page_controls_the_session() {
    let daemon = Daemon::new(laptop());
    let mut gui = Gui::open(&daemon, 1280., 860.);
    gui.wait(4);
    gui.page("Sistema");
    gui.shot("sistema");
    gui.run("click id:touchpad");
    gui.run("click id:tasto-windows");
    gui.run("click id:riavvia-demone");
    assert_eq!(
        gui.calls(),
        [
            "xinput set-prop 11 Device Enabled 0",
            "xmodmap -e keycode 133 = NoSymbol",
            "pkexec systemctl restart rog-control-daemon",
        ]
    );
    gui.run("click id:boot-sound");
    assert_eq!(
        daemon.commands(),
        [r#"{"cmd":"set_boot_sound","value":true}"#]
    );
}
