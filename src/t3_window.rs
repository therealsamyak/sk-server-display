//! Native T3 workspace. A single worker owns the CLI server across window closes.
use std::{collections::HashMap, thread, time::Duration};

use anyhow::Result;
use gpui::{
    App, AppContext as _, Bounds, ClipboardItem, Context, Entity, Global, IntoElement,
    PathPromptOptions, Render, ScrollHandle, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, div, prelude::*, px, rgb, size,
};

use crate::{
    t3_client::{self as client, Message, Thread},
    t3_server,
    wallpaper::PickerInput,
};

enum Action {
    Connect,
    List(String),
    Read(String),
    Send {
        project: String,
        thread: Option<String>,
        text: String,
        provider: String,
        model: String,
    },
    Settle(String),
}

enum Response {
    Ready,
    Threads(Vec<Thread>),
    Messages(client::Conversation),
    Sent(String),
    Settled,
}

impl Action {
    fn run(self) -> Result<Response> {
        Ok(match self {
            Self::Connect => Response::Ready,
            Self::List(project) => Response::Threads(client::list(&project)?),
            Self::Read(id) => Response::Messages(client::show(&id)?),
            Self::Send {
                project,
                thread,
                text,
                provider,
                model,
            } => Response::Sent(match thread {
                Some(id) => {
                    client::send(&id, &text)?;
                    id
                }
                None => client::start(&project, &text, &provider, &model)?,
            }),
            Self::Settle(id) => {
                client::settle(&id)?;
                Response::Settled
            }
        })
    }
}

type Request = (Action, async_channel::Sender<Result<Response>>);
struct Worker {
    requests: async_channel::Sender<Request>,
    stopped: async_channel::Receiver<()>,
    window: Option<WindowHandle<Workspace>>,
    project: Option<String>,
}
impl Global for Worker {}

impl Worker {
    fn new() -> Self {
        let (requests, inbox) = async_channel::unbounded::<Request>();
        let (done, stopped) = async_channel::bounded(1);
        thread::spawn(move || {
            let mut server: Option<t3_server::Server> = None;
            while let Ok((action, reply)) = inbox.recv_blocking() {
                let result = (|| {
                    if !server.as_ref().is_some_and(t3_server::Server::is_running) {
                        drop(server.take());
                        server = Some(t3_server::start()?);
                    }
                    action.run()
                })();
                let _ = reply.try_send(result);
            }
            drop(server);
            let _ = done.try_send(());
        });
        Self {
            requests,
            stopped,
            window: None,
            project: None,
        }
    }
}

pub(crate) fn open(cx: &mut App) -> Result<()> {
    if !cx.has_global::<Worker>() {
        cx.set_global(Worker::new());
        cx.on_app_quit(stop).detach();
    }
    if let Some(handle) = cx.global::<Worker>().window
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return Ok(());
    }
    let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
    let handle = cx.open_window(
        WindowOptions {
            app_id: Some("server-status-display".into()),
            titlebar: Some(TitlebarOptions {
                title: Some("T3 Code".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(440.), px(360.))),
            ..Default::default()
        },
        |_, cx| cx.new(Workspace::new),
    )?;
    cx.global_mut::<Worker>().window = Some(handle);
    Ok(())
}

pub(crate) fn stop(cx: &mut App) -> impl Future<Output = ()> + use<> {
    let stopped = cx.try_global::<Worker>().map(|worker| {
        worker.requests.close();
        worker.stopped.clone()
    });
    let deadline = cx.background_executor().timer(Duration::from_secs(3));
    async move {
        if let Some(stopped) = stopped {
            futures_lite::future::race(
                async {
                    let _ = stopped.recv().await;
                },
                deadline,
            )
            .await;
        }
    }
}

struct Workspace {
    project: Option<String>,
    threads: Vec<Thread>,
    selected: Option<String>,
    messages: Vec<Message>,
    input: Entity<PickerInput>,
    provider: Entity<PickerInput>,
    model: Entity<PickerInput>,
    show_model: bool,
    scroll: ScrollHandle,
    busy: bool,
    polling: bool,
    drafts: HashMap<Option<String>, Entity<PickerInput>>,
    error: Option<String>,
    generation: u64,
    sidebar: bool,
    details: String,
    active: bool,
}

impl Workspace {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            project: cx.global::<Worker>().project.clone(),
            threads: vec![],
            selected: None,
            messages: vec![],
            input: Self::composer(cx),
            provider: cx.new(|cx| PickerInput::new("Provider ID", "Provider ID", false, cx)),
            model: cx.new(|cx| PickerInput::new("Model ID", "Model ID", false, cx)),
            show_model: false,
            scroll: ScrollHandle::new(),
            busy: false,
            polling: false,
            drafts: HashMap::new(),
            error: None,
            generation: 0,
            sidebar: true,
            details: String::new(),
            active: false,
        };
        view.request(Action::Connect, cx);
        cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                if view
                    .update(cx, |view, cx| {
                        if !view.busy
                            && view.active
                            && !view.polling
                            && view.error.is_none()
                            && let Some(id) = view.selected.clone()
                        {
                            view.request(Action::Read(id), cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        view
    }

    fn composer(cx: &mut Context<Self>) -> Entity<PickerInput> {
        cx.new(|cx| PickerInput::new("Message", "Ask T3 Code…", false, cx))
    }

    fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        let (reply, result) = async_channel::bounded(1);
        let submitted = match &action {
            Action::Send { text, .. } => Some(text.clone()),
            _ => None,
        };
        let polling = matches!(action, Action::Read(_)) && !self.messages.is_empty();
        self.generation += 1;
        let generation = self.generation;
        self.polling = polling;
        self.busy = !polling;
        self.error = None;
        let _ = cx.global::<Worker>().requests.try_send((action, reply));
        cx.notify();
        cx.spawn(async move |view, cx| {
            let result = result
                .recv()
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("T3 Code stopped")));
            let _ = view.update(cx, |view, cx| {
                if generation != view.generation {
                    return;
                }
                view.polling = false;
                view.busy = false;
                match result {
                    Err(error) => view.error = Some(error.to_string()),
                    Ok(Response::Ready) => view.refresh(cx),
                    Ok(Response::Threads(threads)) => {
                        view.threads = threads;
                        if let Some(id) = view.selected.clone() {
                            view.request(Action::Read(id), cx);
                        }
                    }
                    Ok(Response::Messages(conversation)) => {
                        view.active = !matches!(
                            conversation.status.as_str(),
                            "completed"
                                | "idle"
                                | "failed"
                                | "settled"
                                | "cancelled"
                                | "interrupted"
                        );
                        if let Some(thread) = view
                            .threads
                            .iter_mut()
                            .find(|t| Some(&t.id) == view.selected.as_ref())
                        {
                            thread.status.clone_from(&conversation.status);
                        }
                        view.details = [
                            conversation.model,
                            conversation.branch,
                            Some(conversation.status),
                        ]
                        .into_iter()
                        .flatten()
                        .collect::<Vec<_>>()
                        .join("   ·   ");
                        let messages = conversation.messages;
                        let follow = view.messages.is_empty()
                            || view.scroll.max_offset().y + view.scroll.offset().y < px(24.);
                        view.messages = messages;
                        if follow {
                            view.scroll.scroll_to_bottom();
                        }
                    }
                    Ok(Response::Sent(id)) => {
                        view.selected = Some(id);
                        if submitted.as_deref()
                            == Some(view.input.read(cx).picker_input_text().trim())
                        {
                            view.input = Self::composer(cx);
                        }
                        view.refresh(cx);
                    }
                    Ok(Response::Settled) => {
                        view.select(None, cx);
                        view.refresh(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &self.project {
            self.request(Action::List(project.clone()), cx);
        }
    }

    fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.generation += 1;
        self.error = None;
        self.active = false;
        self.details.clear();
        self.messages.clear();
        if id != self.selected {
            let next = self
                .drafts
                .remove(&id)
                .unwrap_or_else(|| Self::composer(cx));
            let previous = std::mem::replace(&mut self.input, next);
            if !previous.read(cx).picker_input_text().is_empty() {
                self.drafts.insert(self.selected.clone(), previous);
            }
        }
        self.selected = id.clone();
        if let Some(id) = id {
            self.request(Action::Read(id), cx);
        }
        cx.notify();
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open project".into()),
        });
        cx.spawn(async move |view, cx| {
            let paths = paths.await;
            let _ = view.update(cx, |view, cx| {
                view.busy = false;
                match paths {
                    Ok(Ok(Some(paths))) if !paths.is_empty() => {
                        let Some(path) = paths[0].to_str() else {
                            view.error = Some("Choose a folder with a UTF-8 path.".into());
                            cx.notify();
                            return;
                        };
                        if view.project.as_deref() != Some(path) {
                            view.drafts.clear();
                            view.input = Self::composer(cx);
                        }
                        view.project = Some(path.to_owned());
                        cx.global_mut::<Worker>().project = view.project.clone();
                        view.threads.clear();
                        view.select(None, cx);
                        view.refresh(cx);
                    }
                    Ok(Ok(_)) => {}
                    _ => view.error = Some("Could not open the folder chooser.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else {
            return;
        };
        let text = self.input.read(cx).picker_input_text().trim().to_owned();
        if self.busy || text.is_empty() {
            return;
        }
        self.request(
            Action::Send {
                project,
                thread: self.selected.clone(),
                provider: self.provider.read(cx).picker_input_text().to_owned(),
                model: self.model.read(cx).picker_input_text().to_owned(),
                text,
            },
            cx,
        );
    }
}

fn button(label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(label)
        .flex_none()
        .cursor_pointer()
        .rounded_md()
        .px_3()
        .py_2()
        .text_sm()
        .text_color(rgb(0xd6d6df))
        .hover(|s| s.bg(rgb(0x303038)))
        .child(label)
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = window.viewport_size().width < px(700.);
        let project = self.project.as_deref().unwrap_or("No project selected");
        let title = self
            .selected
            .as_ref()
            .and_then(|id| self.threads.iter().find(|t| &t.id == id))
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "New thread".into());
        let sidebar = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(if compact {
                window.viewport_size().width
            } else {
                px(248.)
            })
            .h_full()
            .p_3()
            .gap_2()
            .bg(rgb(0x101013))
            .border_r_1()
            .border_color(rgb(0x29292f))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().px_2().py_2().text_lg().child("T3 Code"))
                    .when(compact, |row| {
                        row.child(
                            button("Conversation").on_click(cx.listener(|view, _, _, cx| {
                                view.sidebar = false;
                                cx.notify();
                            })),
                        )
                    }),
            )
            .child(
                button("Open folder…")
                    .bg(rgb(0x222229))
                    .on_click(cx.listener(|view, _, _, cx| {
                        if !view.busy {
                            view.choose(cx);
                        }
                    })),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(0xa2a2af))
                    .child(project.to_owned()),
            )
            .child(
                button("+ New thread").on_click(cx.listener(move |view, _, _, cx| {
                    if !view.busy {
                        if view.project.is_none() {
                            view.choose(cx);
                            return;
                        }
                        view.select(None, cx);
                        if compact {
                            view.sidebar = false;
                        }
                    }
                })),
            )
            .child(
                div()
                    .id("threads")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(self.threads.iter().enumerate().map(|(i, thread)| {
                        let id = thread.id.clone();
                        div()
                            .id(("thread", i))
                            .p_2()
                            .rounded_md()
                            .cursor_pointer()
                            .when(self.selected.as_ref() == Some(&id), |row| {
                                row.bg(rgb(0x272731))
                            })
                            .hover(|row| row.bg(rgb(0x303038)))
                            .child(div().truncate().child(thread.title.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(0x9999a8))
                                    .child(thread.status.clone()),
                            )
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if !view.busy {
                                    view.select(Some(id.clone()), cx);
                                    if compact {
                                        view.sidebar = false;
                                    }
                                }
                            }))
                    })),
            )
            .child(button("Refresh").on_click(cx.listener(|view, _, _, cx| {
                if !view.busy {
                    view.request(Action::Connect, cx);
                }
            })));
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(rgb(0x29292f))
            .child(button("Threads").on_click(cx.listener(|view, _, _, cx| {
                view.sidebar = !view.sidebar;
                cx.notify();
            })))
            .child(div().flex_1().min_w_0().truncate().child(title))
            .when(self.busy, |row| {
                row.child(div().text_xs().text_color(rgb(0xb6b7cb)).child("Working…"))
            })
            .when_some(self.selected.clone(), |row, id| {
                row.child(
                    button("Settle").on_click(cx.listener(move |view, _, _, cx| {
                        if !view.busy {
                            view.request(Action::Settle(id.clone()), cx);
                        }
                    })),
                )
            });
        let mut history = div()
            .id("history")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4();
        if self.messages.is_empty() && !self.busy {
            history = history.child(
                div()
                    .mt_8()
                    .px_4()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .items_start()
                    .child(div().text_xl().child(if self.project.is_none() {
                        "Open a project"
                    } else {
                        "What would you like to work on?"
                    }))
                    .when(self.project.is_none(), |card| {
                        card.child(div().text_color(rgb(0xa6a6b3)).child(
                            "Choose a trusted folder. T3 Code can read and change files in it.",
                        ))
                        .child(
                            button("Choose folder…")
                                .bg(rgb(0x5256bf))
                                .on_click(cx.listener(|view, _, _, cx| view.choose(cx))),
                        )
                    }),
            );
        }
        for (i, message) in self.messages.iter().enumerate() {
            let text = message.text.clone();
            history = history.child(
                div()
                    .rounded_lg()
                    .p_3()
                    .mb_3()
                    .when(message.role == "user", |card| card.bg(rgb(0x222229)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .mb_1()
                            .child(div().text_color(rgb(0xadadcd)).child(message.role.clone()))
                            .child(
                                div()
                                    .id(("copy-message", i))
                                    .cursor_pointer()
                                    .text_xs()
                                    .text_color(rgb(0xaaaaba))
                                    .hover(|s| s.text_color(rgb(0xffffff)))
                                    .child("Copy")
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            text.clone(),
                                        ))
                                    }),
                            ),
                    )
                    .child(message.text.clone()),
            );
        }
        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(header)
            .when(!self.details.is_empty(), |body| {
                body.child(
                    div()
                        .px_4()
                        .pt_2()
                        .text_xs()
                        .truncate()
                        .text_color(rgb(0xaaaaba))
                        .child(self.details.clone()),
                )
            })
            .child(history)
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .mx_4()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(0x40242a))
                        .text_color(rgb(0xffc6cd))
                        .child(error),
                )
            })
            .when(self.project.is_some() && self.selected.is_none(), |body| {
                let custom = !self.provider.read(cx).picker_input_text().is_empty()
                    || !self.model.read(cx).picker_input_text().is_empty();
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .pt_2()
                        .child(
                            button(if self.show_model {
                                "Done"
                            } else if custom {
                                "Custom model"
                            } else {
                                "Project default"
                            })
                            .on_click(cx.listener(
                                |view, _, _, cx| {
                                    view.show_model = !view.show_model;
                                    cx.notify();
                                },
                            )),
                        )
                        .when(self.show_model, |row| {
                            row.child(div().flex_1().min_w_0().child(self.provider.clone()))
                                .child(div().flex_1().min_w_0().child(self.model.clone()))
                        }),
                )
            })
            .when(self.project.is_some(), |body| {
                body.child(
                    div()
                        .p_4()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.input.clone())
                                .on_key_down(cx.listener(
                                    |view, event: &gpui::KeyDownEvent, _, cx| {
                                        if event.keystroke.key == "enter" {
                                            view.send(cx);
                                            cx.stop_propagation();
                                        }
                                    },
                                )),
                        )
                        .child(
                            button("Send")
                                .bg(rgb(0x5256bf))
                                .on_click(cx.listener(|view, _, _, cx| view.send(cx))),
                        ),
                )
            });
        div()
            .size_full()
            .font_family(crate::fonts::STATUS_SANS_FONT_FAMILY)
            .flex()
            .bg(rgb(0x16161a))
            .text_color(rgb(0xeaeaf0))
            .text_sm()
            .when(self.sidebar, |root| root.child(sidebar))
            .when(!compact || !self.sidebar, |root| root.child(main))
    }
}
