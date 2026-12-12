use std::io;
use std::mem;

use crossterm::event::KeyEvent;
use crossterm::event::KeyEventKind;

use crate::capture::CaptureSpec;
use crate::command::Command;
use crate::command::CommandParse;
use crate::command::CommandWidget;
use crate::command::DiffTarget;
use crate::command::parse_command;
use crate::diff::model::DiffOutput;
use crate::event_loop::event_loop::EventLoop;
use crate::event_loop::mode::CommandBack;
use crate::event_loop::mode::ExternalCommand;
use crate::event_loop::mode::KeyResult;
use crate::event_loop::mode::Mode;
use crate::repo::repo::DiffTool;
use crate::search::prompt::PromptOutcome;
use crate::terminal::line::Line;
use crate::theme::diff_note_style;

impl EventLoop {
    pub(crate) fn begin_command(
        &mut self,
        back: CommandBack,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = Mode::Command {
            widget: CommandWidget::new(),
            back,
        };
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    fn close_command(
        &mut self,
        back: CommandBack,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        self.mode = back.into_mode();
        self.draw(out)?;
        Ok(KeyResult::Continue)
    }

    pub(crate) async fn on_command_key(
        &mut self,
        key: KeyEvent,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let (mut widget, back) = match mem::replace(&mut self.mode, Mode::Output) {
            Mode::Command { widget, back } => (widget, back),
            other => {
                self.mode = other;
                return Ok(KeyResult::Continue);
            }
        };
        if key.kind != KeyEventKind::Press {
            self.mode = Mode::Command { widget, back };
            return Ok(KeyResult::Continue);
        }
        match widget.on_key(&key) {
            PromptOutcome::Editing => {
                self.mode = Mode::Command { widget, back };
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            PromptOutcome::Redraw => {
                self.mode = Mode::Command { widget, back };
                self.frames.invalidate();
                self.draw(out)?;
                Ok(KeyResult::Continue)
            }
            PromptOutcome::Ignore => {
                self.mode = Mode::Command { widget, back };
                Ok(KeyResult::Continue)
            }
            PromptOutcome::Cancel => self.close_command(back, out),
            PromptOutcome::Submit => {
                let input = widget.take_input();
                match parse_command(&input) {
                    CommandParse::Empty => self.close_command(back, out),
                    CommandParse::Command(Command::Addrm) => {
                        self.run_sl_command(back, vec![String::from("addrm")], out)
                    }
                    CommandParse::Command(Command::Diff { target, stat }) => {
                        self.run_diff_command(back, target, stat, out)
                    }
                    CommandParse::Command(Command::Goto(rev)) => self.run_sl_goto(back, rev, out),
                    CommandParse::Command(Command::Help) => self.open_help(back.help_back(), out),
                    CommandParse::Command(Command::Prev) => {
                        self.run_sl_command(back, vec![String::from("prev")], out)
                    }
                    CommandParse::Command(Command::Next) => {
                        self.run_sl_command(back, vec![String::from("next")], out)
                    }
                    CommandParse::Command(Command::Show { rev, stat }) => {
                        self.run_show_command(back, rev, stat, out)
                    }
                    CommandParse::Command(Command::Sl) => {
                        if matches!(back, CommandBack::Smartlog) {
                            self.close_command(back, out)
                        } else {
                            self.mode = back.into_mode();
                            self.open_smartlog(out).await
                        }
                    }
                    CommandParse::Error(msg) => {
                        self.status_error = Some(msg);
                        self.close_command(back, out)
                    }
                }
            }
        }
    }

    fn open_capture_spec(
        &mut self,
        spec: CaptureSpec,
        stat: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let loading_label = format!("loading {}", spec.mode_status());
        {
            let mut slot = self.spec.lock().unwrap();
            *slot = spec;
        }
        self.disable_smartlog_poll();
        self.smartlog_from_files = false;
        self.search.clear_match();
        let loading = DiffOutput::message(&loading_label);
        self.output = loading.clone();
        self.renderer.set_diff(loading);
        self.search.apply_highlight(&mut self.renderer);
        self.renderer.scroll_top();
        self.output_status = None;
        if stat {
            self.file_list_index = 0;
            self.mode = Mode::Files;
            self.help_renderer
                .set_lines(vec![Line::from_styled(&loading_label, diff_note_style())]);
            self.help_renderer.scroll_top();
        } else {
            self.mode = Mode::Output;
        }
        self.draw(out)?;
        Ok(KeyResult::Refresh)
    }

    fn run_diff_command(
        &mut self,
        back: CommandBack,
        target: DiffTarget,
        stat: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(tool) = self.tool else {
            self.status_error = Some(String::from("not an sl or git repository"));
            return self.close_command(back, out);
        };
        let spec = match target {
            DiffTarget::Default => CaptureSpec::Live { tool, rev: None },
            DiffTarget::Rev(rev) => CaptureSpec::Live {
                tool,
                rev: Some(rev),
            },
            DiffTarget::Change(commit) => CaptureSpec::Commit { tool, commit },
        };
        self.open_capture_spec(spec, stat, out)
    }

    fn run_show_command(
        &mut self,
        back: CommandBack,
        rev: Option<String>,
        stat: bool,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let Some(tool) = self.tool else {
            self.status_error = Some(String::from("not an sl or git repository"));
            return self.close_command(back, out);
        };
        let commit = match rev {
            Some(rev) => rev,
            None => match back {
                CommandBack::Smartlog => {
                    let selected = self.smartlog.as_ref().and_then(|view| {
                        let index = self.smartlog_sel.as_ref()?.resolve(view)?;
                        let commit = view.commits.get(index)?;
                        if index == 0 && commit.current {
                            Some(String::from("."))
                        } else {
                            Some(commit.node.0.clone())
                        }
                    });
                    let Some(rev) = selected else {
                        self.status_error = Some(String::from("no commit selected"));
                        return self.close_command(back, out);
                    };
                    rev
                }
                _ => match tool {
                    DiffTool::Sl => String::from("."),
                    DiffTool::Git => String::from("HEAD"),
                },
            },
        };
        let spec = CaptureSpec::Commit { tool, commit };
        self.open_capture_spec(spec, stat, out)
    }

    fn run_sl_goto(
        &mut self,
        back: CommandBack,
        rev: Option<String>,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        let rev = match rev {
            Some(rev) => rev,
            None => {
                if !matches!(back, CommandBack::Smartlog) {
                    self.status_error = Some(String::from("goto requires smartlog"));
                    return self.close_command(back, out);
                }
                let selected = self.smartlog.as_ref().and_then(|view| {
                    let index = self.smartlog_sel.as_ref()?.resolve(view)?;
                    Some(view.commits.get(index)?.node.0.clone())
                });
                let Some(rev) = selected else {
                    self.status_error = Some(String::from("no commit selected"));
                    return self.close_command(back, out);
                };
                rev
            }
        };
        self.run_sl_command(back, vec![String::from("goto"), rev], out)
    }

    fn run_sl_command(
        &mut self,
        back: CommandBack,
        args: Vec<String>,
        out: &mut io::Stdout,
    ) -> anyhow::Result<KeyResult> {
        if self.tool != Some(DiffTool::Sl) {
            self.status_error = Some(String::from("command requires sl"));
            return self.close_command(back, out);
        }
        self.close_command(back, out)?;
        Ok(KeyResult::RunExternal(ExternalCommand {
            program: "sl",
            args,
        }))
    }
}
