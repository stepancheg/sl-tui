mod capture;
mod cli;
mod command;
mod diff;
mod event_loop;
mod help;
mod interval_arg;
mod render;
mod repo;
mod search;
mod smartlog;
mod terminal;
mod theme;
mod util;

use std::cmp;
use std::panic;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU32;

use clap::Parser;
use tokio::sync::mpsc;
use tokio_util::task::AbortOnDropHandle;

use crate::capture::spec::CaptureSpec;
use crate::capture::worker::capture_command_output_loop;
use crate::cli::Args;
use crate::cli::capture_spec;
use crate::cli::initial_context;
use crate::cli::start_view;
use crate::event_loop::capture::CaptureState;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::smartlog::SmartlogState;
use crate::repo::pr_status::actor::PrStatusActor;
use crate::repo::repo::MAX_CONTEXT;
use crate::repo::repo::diff_tool;
use crate::repo::sl::smartlog_actor::SmartlogActor;
use crate::search::history::store::History;
use crate::terminal::bg::query_terminal_bg;
use crate::terminal::guard::TerminalGuard;
use crate::terminal::guard::restore_terminal;
use crate::terminal::key_reader::KeyReader;
use crate::terminal::size::terminal_size;
use crate::util::notify_pair::NotifyTx;

fn install_panic_hook() {
    let original = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore_terminal();
        original(info);
    }));
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let spec = capture_spec(&args)?;
    // Smartlog and `:diff` / `:show` need the repo tool. A PR diff may
    // run outside a repository, in which case there is no tool.
    let tool = match &spec {
        CaptureSpec::Live { tool, .. } => Some(*tool),
        CaptureSpec::Commit { tool, .. } => Some(*tool),
        CaptureSpec::Fixed { .. } => diff_tool().ok(),
    };
    let start_view = start_view(&args, tool)?;
    let spec = Arc::new(Mutex::new(spec));
    let context = Arc::new(AtomicU32::new(cmp::min(
        initial_context(&args),
        MAX_CONTEXT,
    )));
    let history = History::load_from_home().await;

    install_panic_hook();
    // Query before running the initial command or entering raw mode so
    // queued user keypresses do not interfere with the OSC 11 response.
    let terminal_bg = query_terminal_bg();

    // Capture the first snapshot on the primary screen so the alternate
    // screen is not shown empty while the command runs.
    let (output_tx, mut output_rx) = mpsc::channel(1);
    let (refresh_tx, refresh_rx) = NotifyTx::pair();
    let capture_task = AbortOnDropHandle::new(tokio::spawn(capture_command_output_loop(
        Arc::clone(&spec),
        Arc::clone(&context),
        args.interval.as_duration(),
        output_tx,
        refresh_rx,
    )));
    let Some(first_lines) = output_rx.recv().await else {
        capture_task.await?;
        return Ok(());
    };

    let _guard = TerminalGuard::enter_alt_mode()?;
    let size = terminal_size()?;

    // One reader thread: crossterm events must not be polled concurrently.
    let keys = KeyReader::spawn();

    // Spawn the tree actors first and hand their channel ends to the
    // UI loop. The handles stay in this scope until `run` returns.
    let smartlog_actor = SmartlogActor::spawn(tool, args.interval.as_duration());
    let pr_status_actor = PrStatusActor::spawn();
    let capture = CaptureState::new(spec, context, tool);
    let smartlog = SmartlogState::new(smartlog_actor.poll, pr_status_actor.job_tx);
    EventLoop::new(terminal_bg, history, size, capture, start_view, smartlog)
        .run(
            first_lines,
            output_rx,
            keys,
            refresh_tx,
            capture_task,
            smartlog_actor.views_rx,
            pr_status_actor.result_rx,
        )
        .await
}
