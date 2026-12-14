//! Whether a meeting is going on in the open chat, for a banner with Join.
//!
//! The chat says so itself: Teams writes "meeting started" into it, and "meeting ended" with the
//! same call when it is over. An end can be missed, so Teams is also asked, through `tern-call
//! live`: when the chat is opened, when its call messages change, and now and then while the banner
//! is shown. What Teams answers wins until the chat's call messages change again.

use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use gtk4::{gio, glib};
use store::MessageRecord;
use teams_core::{CallPhase, CallType, call_event};

/// A meeting that started longer ago than this, without an end, is taken to be over, unless
/// Teams says otherwise.
pub const LONGEST: chrono::Duration = chrono::Duration::hours(12);
/// While the banner is shown Teams is asked again this often, in case the end was missed.
const AGAIN_SHOWN: Duration = Duration::from_secs(120);
/// And while it is not, in case a meeting started without a word in the chat.
const AGAIN_HIDDEN: Duration = Duration::from_secs(600);
/// After a failed question, before the next.
const AGAIN_FAILED: Duration = Duration::from_secs(300);

/// A meeting the chat says started and has not ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub call: String,
    pub at: DateTime<Utc>,
}

/// The meeting the chat's own messages say is going on, of `messages` oldest first.
pub fn started(messages: &[MessageRecord], now: DateTime<Utc>) -> Option<Started> {
    let mut on: Option<Started> = None;
    for message in messages {
        let Some(event) = call_event(message) else {
            continue;
        };
        match event.phase {
            CallPhase::Started if event.call_type == CallType::Meeting => {
                on = Some(Started {
                    call: event.call_id,
                    at: message.created_at,
                });
            }
            CallPhase::Ended if on.as_ref().is_some_and(|on| on.call == event.call_id) => {
                on = None;
            }
            _ => {}
        }
    }
    on.filter(|on| now - on.at < LONGEST)
}

/// Whether Teams is asked about `chat` at all: group and meeting chats, not 1:1s or channels.
pub fn askable(chat: &str) -> bool {
    chat.starts_with("19:") && chat.ends_with("@thread.v2")
}

/// What Teams answered, and what the chat said then.
#[derive(Debug, Clone)]
struct Answer {
    at: Instant,
    /// The call the chat's messages named when Teams was asked.
    call: Option<String>,
    /// `None` when Teams could not be asked.
    live: Option<bool>,
}

/// What is known of the open chat's meeting.
#[derive(Debug, Default)]
pub struct Live {
    chat: Option<String>,
    started: Option<Started>,
    answer: Option<Answer>,
    asking: bool,
}

impl Live {
    /// The open chat and what its messages say; another chat forgets what was known.
    pub fn read(&mut self, chat: &str, started: Option<Started>) {
        if self.chat.as_deref() != Some(chat) {
            *self = Live {
                chat: Some(chat.to_owned()),
                ..Live::default()
            };
        }
        self.started = started;
    }

    pub fn chat(&self) -> Option<&str> {
        self.chat.as_deref()
    }

    fn call(&self) -> Option<&str> {
        self.started.as_ref().map(|started| started.call.as_str())
    }

    /// What Teams said, if it still holds: the chat's call messages have not changed since.
    fn answered(&self) -> Option<bool> {
        let answer = self.answer.as_ref()?;
        (answer.call.as_deref() == self.call())
            .then_some(answer.live)
            .flatten()
    }

    /// Whether a meeting is going on.
    pub fn shown(&self) -> bool {
        self.answered().unwrap_or(self.started.is_some())
    }

    /// Whether Teams is to be asked now; if so, it counts as asked until `answered`.
    pub fn ask(&mut self, now: Instant) -> Option<String> {
        let chat = self.chat.clone().filter(|chat| askable(chat))?;
        if self.asking {
            return None;
        }
        let due = match &self.answer {
            None => true,
            Some(answer) if answer.call.as_deref() != self.call() => true,
            Some(answer) => {
                let again = match answer.live {
                    None => AGAIN_FAILED,
                    Some(_) if self.shown() => AGAIN_SHOWN,
                    Some(_) => AGAIN_HIDDEN,
                };
                now.duration_since(answer.at) >= again
            }
        };
        if due {
            self.asking = true;
        }
        due.then_some(chat)
    }

    /// Teams' answer about `chat`: `None` when it could not be asked.
    pub fn answer(&mut self, chat: &str, live: Option<bool>, now: Instant) {
        if self.chat.as_deref() != Some(chat) {
            return;
        }
        self.asking = false;
        self.answer = Some(Answer {
            at: now,
            call: self.call().map(str::to_owned),
            live,
        });
    }
}

/// Asks Teams, through `tern-call`, whether a meeting is going on in `chat`: `None` when it could
/// not be asked.
pub async fn ask(chat: &str) -> Option<bool> {
    let program = tern_ipc::program("tern-call");
    let arguments = [program.as_os_str(), "live".as_ref(), chat.as_ref()];
    let process = gio::Subprocess::newv(
        &arguments,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .ok()?;
    let answered = process.communicate_utf8_future(None);
    let (said, _) = glib::future_with_timeout(Duration::from_secs(30), answered)
        .await
        .ok()?
        .ok()?;
    match said?.trim() {
        "live" => Some(true),
        "not live" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, minutes_ago: i64, json: &str) -> MessageRecord {
        MessageRecord {
            conversation_id: "19:meeting_x@thread.v2".into(),
            message_id: id.into(),
            created_at: now() - chrono::Duration::minutes(minutes_ago),
            call_event_json: Some(json.into()),
            ..MessageRecord::default()
        }
    }

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(1_791_600_000, 0).unwrap()
    }

    fn json(phase: &str, kind: &str, call: &str) -> String {
        serde_json::json!({
            "phase": phase, "call_type": kind, "call_id": call, "duration_seconds": null,
            "initiator_id": null, "initiator_name": null, "participant_ids": [],
        })
        .to_string()
    }

    #[test]
    fn the_chat_says_when_its_meeting_is_on() {
        let start = event("1", 30, &json("Started", "Meeting", "a"));
        let end = event("2", 5, &json("Ended", "Meeting", "a"));
        let text = MessageRecord {
            message_id: "3".into(),
            created_at: now(),
            ..MessageRecord::default()
        };
        let on = started(&[start.clone(), text.clone()], now()).expect("on");
        assert_eq!(on.call, "a");
        assert_eq!(started(&[start.clone(), end.clone(), text], now()), None);
        // The end of another call ends nothing.
        let other = event("4", 2, &json("Ended", "Meeting", "b"));
        assert!(started(&[start.clone(), other], now()).is_some());
        // A group call is not a meeting; an old start is taken to be over.
        assert_eq!(
            started(&[event("5", 1, &json("Started", "Call", "c"))], now()),
            None
        );
        assert_eq!(
            started(
                &[event("6", 13 * 60, &json("Started", "Meeting", "d"))],
                now()
            ),
            None
        );
        // A new meeting after one that ended.
        let again = event("7", 1, &json("Started", "Meeting", "e"));
        assert_eq!(started(&[start, end, again], now()).unwrap().call, "e");
    }

    #[test]
    fn teams_is_asked_and_wins_until_the_chat_changes() {
        let chat = "19:meeting_x@thread.v2";
        let on = Some(Started {
            call: "a".into(),
            at: now(),
        });
        let mut live = Live::default();
        let t = Instant::now();
        live.read(chat, on.clone());
        assert!(live.shown());
        assert_eq!(live.ask(t).as_deref(), Some(chat));
        // Once at a time.
        assert_eq!(live.ask(t), None);
        live.answer(chat, Some(false), t);
        assert!(!live.shown(), "Teams says the meeting is over");
        assert_eq!(live.ask(t + Duration::from_secs(60)), None);
        // A new start in the chat is believed until Teams is asked again.
        live.read(
            chat,
            Some(Started {
                call: "b".into(),
                at: now(),
            }),
        );
        assert!(live.shown());
        assert!(live.ask(t + Duration::from_secs(61)).is_some());
        live.answer(chat, Some(true), t + Duration::from_secs(62));
        assert!(live.shown());
        // Asked again while shown, in case the end is missed.
        assert_eq!(live.ask(t + Duration::from_secs(100)), None);
        assert!(
            live.ask(t + Duration::from_secs(62) + AGAIN_SHOWN)
                .is_some()
        );
        // Teams could not be asked: the chat is believed.
        live.answer(chat, None, t + Duration::from_secs(200));
        assert!(live.shown());
        // The chat says it ended: believed, and Teams asked again.
        live.read(chat, None);
        assert!(!live.shown());
        let later = t + Duration::from_secs(201);
        assert!(live.ask(later).is_some());
        // Teams knows of a meeting the chat said nothing of.
        live.answer(chat, Some(true), later);
        assert!(live.shown());
    }

    #[test]
    fn another_chat_starts_afresh() {
        let mut live = Live::default();
        let t = Instant::now();
        live.read("19:a@thread.v2", None);
        assert!(live.ask(t).is_some());
        live.read("19:b@thread.v2", None);
        live.answer("19:a@thread.v2", Some(true), t);
        assert!(!live.shown());
        assert!(live.ask(t).is_some());
        live.read("19:x_y@unq.gbl.spaces", None);
        assert_eq!(live.ask(t), None, "1:1 chats have no meetings");
    }
}
