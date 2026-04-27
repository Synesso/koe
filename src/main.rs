mod app;
mod nostr;
mod render;
mod storage;
mod ui;

use std::io::stdout;
use std::time::Duration;

use anyhow::Result;
use app::{App, AppCommand};
use crossterm::{
    ExecutableCommand,
    event::{self, Event},
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use nostr::NetworkHandle;
use ratatui::{Terminal, prelude::CrosstermBackend};
use tokio::sync::mpsc;

#[cfg(all(feature = "ghostty-render", unix))]
fn redirect_ghostty_stderr() {
    use std::fs::File;
    use std::os::fd::AsRawFd;

    if let Ok(log) = File::create("/tmp/koe-ghostty.log") {
        unsafe {
            libc::dup2(log.as_raw_fd(), libc::STDERR_FILENO);
        }
    }
}

#[cfg(not(all(feature = "ghostty-render", unix)))]
fn redirect_ghostty_stderr() {}

struct TerminalCleanup;

impl TerminalCleanup {
    fn setup() -> Result<Self> {
        enable_raw_mode()?;
        stdout().execute(EnterAlternateScreen)?;
        Ok(Self)
    }
}

impl Drop for TerminalCleanup {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = stdout().execute(LeaveAlternateScreen);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    redirect_ghostty_stderr();
    let _cleanup = TerminalCleanup::setup()?;
    let backend = CrosstermBackend::new(stdout());
    let mut terminal = Terminal::new(backend)?;
    let mut app = App::load()?;

    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let mut network = app
        .has_identity()
        .then(|| NetworkHandle::spawn(app.config(), event_tx.clone()));

    loop {
        while let Ok(event) = event_rx.try_recv() {
            app.apply_network_event(event);
        }

        terminal.draw(|frame| ui::render(frame, &mut app))?;

        if app.should_quit() {
            break;
        }

        if event::poll(Duration::from_millis(100))? {
            match event::read()? {
                Event::Key(key) => {
                    if let Some(command) = app.handle_key_event(key) {
                        dispatch_command(command, &mut network, &event_tx).await;
                    }
                }
                Event::Resize(_, _) => {}
                _ => {}
            }
        }

        if let Some(command) = app.take_due_thread_load() {
            dispatch_command(command, &mut network, &event_tx).await;
        }
    }

    if let Some(network) = network {
        network.shutdown().await;
    }

    Ok(())
}

async fn dispatch_command(
    command: AppCommand,
    network: &mut Option<NetworkHandle>,
    event_tx: &mpsc::UnboundedSender<app::NetworkEvent>,
) {
    match command {
        AppCommand::LaunchNetwork(config) => {
            if let Some(active_network) = network.take() {
                active_network.shutdown().await;
            }
            *network = Some(NetworkHandle::spawn(config, event_tx.clone()));
        }
        AppCommand::Refresh => {
            if let Some(active_network) = network.as_ref() {
                active_network.refresh();
            }
        }
        AppCommand::Publish(text) => {
            if let Some(active_network) = network.as_ref() {
                active_network.publish(text);
            }
        }
        AppCommand::SetFollowing(pubkeys) => {
            if let Some(active_network) = network.as_ref() {
                active_network.set_following(pubkeys);
            }
        }
        AppCommand::LoadThread(ids) => {
            if let Some(active_network) = network.as_ref() {
                active_network.load_thread(ids);
            }
        }
    }
}
