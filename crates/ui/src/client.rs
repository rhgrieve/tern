//! The connection to the daemon, on its own thread.

use std::rc::Rc;
use std::time::Duration;

use tern_ipc::{Availability, Event, Request, Response};
use tokio::sync::{Semaphore, mpsc};

#[derive(Debug, Clone)]
pub enum News {
    Event(Event),
    /// The daemon is not there (any more); the cache still is.
    Gone,
    /// Asking for older messages ended; `true` when it worked.
    Older {
        conversation: String,
        done: bool,
    },
    /// The daemon did not take a message or an edit; what was written must not be lost.
    Unsent {
        request: Box<Request>,
        reason: String,
    },
    /// Whether people are there.
    Presence(Vec<(String, Availability)>),
    /// A picture that was asked for is here, or cannot be had.
    Picture {
        url: String,
        here: bool,
    },
    /// A file of a message shown as the picture `url` is at `path`, or cannot be had.
    FilePicture {
        url: String,
        path: Option<std::path::PathBuf>,
    },
    /// The service answered a reaction.
    Reacted {
        message: String,
        emoji: String,
        on: bool,
        refused: Option<String>,
    },
    /// The service answered a pin.
    Pinned {
        conversation: String,
        on: bool,
        refused: Option<String>,
    },
    /// A request was refused.
    Refused(String),
}

#[derive(Clone)]
pub struct Client {
    requests: mpsc::UnboundedSender<Request>,
}

const GONE: &str = "the background service is not running";
/// Pictures fetched at once; a chat can have many.
const PICTURES: usize = 4;
const RETRY: Duration = Duration::from_secs(2);
/// Some requests go to the service and back.
const PATIENCE: Duration = Duration::from_secs(60);

impl Client {
    pub fn start() -> (Client, mpsc::UnboundedReceiver<News>) {
        let (requests, queue) = mpsc::unbounded_channel();
        let (news, received) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            if let Ok(runtime) = runtime {
                tokio::task::LocalSet::new().block_on(&runtime, run(queue, news));
            }
        });
        (Client { requests }, received)
    }

    /// Nobody answers; for the demo.
    pub fn nowhere() -> Client {
        Client {
            requests: mpsc::unbounded_channel().0,
        }
    }

    pub fn ask(&self, request: Request) {
        let _ = self.requests.send(request);
    }
}

async fn run(mut queue: mpsc::UnboundedReceiver<Request>, news: mpsc::UnboundedSender<News>) {
    let follow = async {
        loop {
            let _ = tern_ipc::watch(|event| drop(news.send(News::Event(event)))).await;
            if news.send(News::Gone).is_err() {
                return;
            }
            tokio::time::sleep(RETRY).await;
        }
    };
    // In the order they were clicked, but not held up by messages.
    let (react, mut reactions) = mpsc::unbounded_channel();
    let reacted = news.clone();
    tokio::task::spawn_local(async move {
        while let Some(request) = reactions.recv().await {
            answer(request, reacted.clone()).await;
        }
    });
    let pictures = Rc::new(Semaphore::new(PICTURES));
    let ask = async {
        while let Some(request) = queue.recv().await {
            let news = news.clone();
            if matches!(request, Request::React { .. } | Request::Pin { .. }) {
                let _ = react.send(request);
            } else if matches!(request, Request::Send { .. }) {
                // In the order they were written.
                answer(request, news).await;
            } else if matches!(request, Request::Picture { .. } | Request::File { .. }) {
                let pictures = pictures.clone();
                tokio::task::spawn_local(async move {
                    let _turn = pictures.acquire().await;
                    answer(request, news).await;
                });
            } else {
                tokio::task::spawn_local(answer(request, news));
            }
        }
    };
    tokio::select! {
        () = follow => {}
        () = ask => {}
    }
}

async fn answer(request: Request, news: mpsc::UnboundedSender<News>) {
    let outcome = tern_ipc::ask_within(&request, PATIENCE).await;
    if let Request::Older { conversation } = request {
        let done = matches!(outcome, Ok(Response::Done));
        let _ = news.send(News::Older { conversation, done });
        return;
    }
    if let Request::Presence { .. } = request {
        if let Ok(Response::Presence(people)) = outcome {
            let _ = news.send(News::Presence(people));
        }
        return;
    }
    if let Request::Picture { url } = request {
        let here = matches!(outcome, Ok(Response::Done));
        let _ = news.send(News::Picture { url, here });
        return;
    }
    // Only pictures ask for files.
    if let Request::File {
        conversation,
        message,
        index,
    } = request
    {
        let path = match outcome {
            Ok(Response::Path(path)) => Some(path),
            _ => None,
        };
        let url = tern_engine::file_picture(&conversation, &message, index);
        let _ = news.send(News::FilePicture { url, path });
        return;
    }
    if let Request::Pin { conversation, on } = request {
        let refused = match outcome {
            Ok(Response::Error(error)) => Some(error),
            Ok(_) => None,
            Err(_) => Some(GONE.to_owned()),
        };
        let _ = news.send(News::Pinned {
            conversation,
            on,
            refused,
        });
        return;
    }
    if let Request::React {
        message, emoji, on, ..
    } = request
    {
        let refused = match outcome {
            Ok(Response::Error(error)) => Some(error),
            Ok(_) => None,
            Err(_) => Some(GONE.to_owned()),
        };
        let _ = news.send(News::Reacted {
            message,
            emoji,
            on,
            refused,
        });
        return;
    }
    let refusal = match outcome {
        Ok(Response::Error(error)) => error,
        Ok(_) => {
            if let Request::Send { files, .. } = &request {
                crate::composer::forget_pasted(files);
            }
            return;
        }
        Err(_) => GONE.to_owned(),
    };
    if matches!(request, Request::Send { .. } | Request::Edit { .. }) {
        let _ = news.send(News::Unsent {
            request: Box::new(request),
            reason: refusal,
        });
        return;
    }
    // Nobody asked for these in so many words.
    if !matches!(
        request,
        Request::MarkRead { .. }
            | Request::Agenda
            | Request::Look { .. }
            | Request::Pictures { .. }
            | Request::Receipts { .. }
            | Request::Viewing { .. }
            | Request::Typing { .. }
    ) {
        let _ = news.send(News::Refused(refusal));
    }
}
