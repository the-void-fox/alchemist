//! Alchemist — Wayland-композитор, в котором раскладку окон дают плагины.

mod animation;
mod backend;
mod binds;
mod config;
#[cfg(feature = "cursor-hide")]
mod cursor;
#[cfg(not(feature = "cursor-hide"))]
#[path = "cursor_off.rs"]
mod cursor;
mod decor;
mod drop_hint;
mod effects;
mod extensions;
mod grabs;
mod handlers;
mod idle;
mod input;
#[cfg(feature = "ipc")]
mod input_knobs;
#[cfg(feature = "ipc")]
mod ipc;
#[cfg(not(feature = "ipc"))]
#[path = "ipc_off.rs"]
mod ipc;
mod monitors;
#[cfg(feature = "ipc")]
mod output_states;
mod outputs;
mod permissions;
mod plugins;
#[cfg(feature = "presentation")]
mod presentation;
#[cfg(not(feature = "presentation"))]
#[path = "presentation_off.rs"]
mod presentation;
mod rules;
mod runs;
#[cfg(feature = "screencopy")]
mod screencopy;
#[cfg(not(feature = "screencopy"))]
#[path = "screencopy_off.rs"]
mod screencopy;
#[cfg(feature = "script-input")]
mod script_input;
mod session;
mod shortcuts;
mod signals;
mod state;
#[cfg(feature = "tabs")]
mod tabs;
#[cfg(not(feature = "tabs"))]
#[path = "tabs_off.rs"]
mod tabs;
mod views;
mod workspace;
// X11-программы через xwayland-satellite — cargo-фича `x11`.
#[cfg(feature = "x11")]
mod xwayland;
#[cfg(not(feature = "x11"))]
#[path = "xwayland_off.rs"]
mod xwayland;

use std::{env, io::IsTerminal, path::PathBuf, process::Command};

use anyhow::{Context, Result, bail};
use smithay::reexports::{calloop::EventLoop, wayland_server::Display};
use tracing::info;
use tracing_subscriber::EnvFilter;

use crate::{
    plugins::Registry,
    state::{Alchemist, Setup},
};

const HELP: &str = "\
alchemist — Wayland-композитор, в котором раскладку окон дают плагины

  alchemist [--config ПУТЬ] [-- КОМАНДА…]   запустить; КОМАНДА откроется внутри
  alchemist --check [--config ПУТЬ]         проверить конфиг и показать плагины
  alchemist msg ЗАПРОС…                     спросить запущенный или дать команду
                                            (alchemist msg --help)

Запущенный с текстовой консоли (TTY) — сам выводит картинку на мониторы.
Запущенный в графическом сеансе — открывается окном внутри него.
Ctrl+Alt+F1…F12 переключают консоли, Mod+Shift+E — выход.

Конфиг по умолчанию: $XDG_CONFIG_HOME/alchemist/config.toml, поверх
системного (/etc/xdg/alchemist/config.toml); выбор из интерфейса — в Соли
(sal/alchemist.nix). Поменяли — применится на ходу, что можно.
Подробнее в журнале: RUST_LOG=debug.";

/// Сколько событий композитор держит для программы, которая на миг
/// перестала читать (занята, система под нагрузкой). Сверх очереди в ядре
/// (около 280 мелких записей) по умолчанию лишь 4 КиБ: мышь на 1000 Гц
/// переполняет их за полсекунды, и программу отключают — она видит «обрыв
/// канала». Мебибайт — десятки секунд движения мыши; память берётся, только
/// когда очередь и правда растёт.
const CLIENT_QUEUE: usize = 1 << 20;

struct Args {
    config: Option<PathBuf>,
    check: bool,
    command: Vec<String>,
}

fn parse_args() -> Result<Option<Args>> {
    let mut args = Args {
        config: None,
        check: false,
        command: Vec::new(),
    };
    let mut it = env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                args.config = Some(it.next().context("--config: нужен путь")?.into())
            }
            "--check" => args.check = true,
            "-h" | "--help" => {
                let (usage, rest) = HELP.split_once("\n\n").unwrap_or((HELP, ""));
                let (commands, rest) = rest.split_once("\n\n").unwrap_or((rest, ""));
                println!("{usage}\n\n{commands}\n{}\n{rest}", plugins::cli_help());
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("alchemist {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--" => {
                args.command = it.collect();
                break;
            }
            other => bail!("непонятный аргумент «{other}»; см. --help"),
        }
    }
    Ok(Some(args))
}

fn main() -> Result<()> {
    let argv: Vec<String> = env::args().skip(1).collect();
    match argv.split_first().map(|(a, rest)| (a.as_str(), rest)) {
        Some(("msg", rest)) => return ipc::msg(rest),
        Some((name, rest)) if let Some(cli) = plugins::cli(name) => {
            print!("{}", (cli.run)(rest).map_err(|e| anyhow::anyhow!(e))?);
            return Ok(());
        }
        _ => {}
    }
    // Журнал — в stderr: stdout остаётся для --check.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("warn,alchemist=info")),
        )
        .init();

    let Some(args) = parse_args()? else {
        return Ok(());
    };
    // До видеокарты и её потоков: маску сигналов они унаследуют.
    let signals = signals::block()?;

    let source = config::Source::new(args.config.as_deref());
    let (config, table) = source.load()?;
    let registry = Registry::load(&config)?;
    let layouts = registry.resolve(&config.layout)?;
    // Внутри другого композитора Super занят им: Mod по умолчанию — Alt.
    let nested = env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some();
    let modkey = binds::modifier(config.input.modifier, nested);
    let binds = binds::parse(&config.binds, &config.modes, modkey, &registry)?;
    rules::Rules::check_keys(&config.rules, &plugins::rule_keys());

    if args.check {
        println!("конфиг: встроенный");
        for layer in source.layers() {
            println!("  поверх: {}", layer.display());
        }
        println!("плагины:");
        for plugin in plugins::built() {
            let on = registry.plugins().iter().any(|p| p.name() == plugin.name());
            println!(
                "  {} {:<10} {}",
                if on { "+" } else { "-" },
                plugin.name(),
                plugin.about()
            );
        }
        println!("столы: {}", layouts.workspaces.join(" "));
        println!("layout-next: {}", layouts.cycle.join(" → "));
        println!("сочетаний: {}", binds.len());
        println!("автозапуск: {}", config.autostart.len());
        return Ok(());
    }

    let mut event_loop: EventLoop<Alchemist> = EventLoop::try_new()?;
    let display: Display<Alchemist> = Display::new()?;
    display
        .handle()
        .backend_handle()
        .set_default_max_buffer_size(CLIENT_QUEUE);
    let extensions = registry.new_extensions()?;
    let setup = Setup {
        registry,
        layouts,
        binds,
        modkey,
        input: config.input,
        outputs: config.outputs,
        animations: config.animations,
        decorations: config.decorations,
        rules: rules::Rules::compile(&config.rules)?,
        permissions: config.permissions,
        workspaces: config.workspaces,
        render: config.render,
        extensions,
        source,
        table,
        nested,
    };
    let mut state = Alchemist::new(&mut event_loop, display, setup)?;
    if nested {
        backend::winit::init(&mut event_loop, &mut state)?;
        state.apply_outputs();
    } else {
        backend::udev::init(&mut event_loop, &mut state)?;
    }

    signals::listen(signals, &state.loop_handle)?;
    // Поменялся слой конфига — применить на ходу, что можно.
    if config.config.watch {
        state.watch_config();
    }

    // Дополнения — за работу: таймеры бездействия считают от запуска.
    state.ext_started();
    // X-дисплей — до первой программы, чтобы она получила DISPLAY.
    state.xwayland = xwayland::Xwayland::setup(&config.xwayland, &state.loop_handle);

    info!("WAYLAND_DISPLAY={}", state.socket_name.to_string_lossy());
    // Сокет — до первой программы: путь к нему у неё в окружении.
    state.ipc = ipc::Ipc::start(&state.socket_name.clone(), &state.loop_handle, &config.ipc);
    // Порталам и службам пользователя — наш дисплей. Останавливается при
    // выходе, раньше состояния: объявлен после него.
    let _session =
        (!nested && config.session.systemd).then(|| session::Session::start(state.session_env()));
    for command in &config.autostart {
        info!("автозапуск: {command}");
        state.spawn_shell(command);
    }
    if let Some((program, rest)) = args.command.split_first() {
        let mut command = Command::new(program);
        command.args(rest);
        state.spawn(command);
    }

    // После каждого витка: убрать закрытые окна и меню, отдать клиентам
    // накопленные сообщения.
    event_loop.run(None, &mut state, |state| {
        state.space.refresh();
        state.popups.cleanup();
        state.check_popup_grab();
        state.ipc_events();
        let _ = state.display_handle.flush_clients();
    })?;
    Ok(())
}
