use gpui_kit::{px, size};
use rog_control_gui::{Assets, Desktop, Socket, gpu_env, init, open};

fn main() {
    gpu_env::keep_nvidia_asleep();
    gpui_kit::application().with_assets(Assets).run(|cx| {
        init(cx);
        open(
            Socket::default(),
            Desktop::system(),
            size(px(1280.), px(860.)),
            cx,
        );
        cx.activate(true);
    });
}
