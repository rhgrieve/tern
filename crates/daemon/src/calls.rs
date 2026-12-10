//! Who is calling. Calls are told on a push connection of their own: it has to register as something
//! that can ring, and the one for messages should not depend on that.
//!
//! This connection does not answer: it keeps the push, and `tern-call`, started by the window,
//! answers with it. It does not join the call, so nobody tells it when the ringing ends either:
//! that is noticed in the chat, or assumed after a while.

use std::collections::VecDeque;
use std::io::Read;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chatsvc::realtime::{Realtime, RealtimeConfig, RealtimeEvent, StatusKind};
use flate2::read::{DeflateDecoder, GzDecoder, ZlibDecoder};
use serde_json::Value;
use session::Session;
use tokio::sync::{mpsc, oneshot};

/// Notifications about calls, of one person and of a group.
const CALLS: [u64; 2] = [107, 109];
const MAX_INFLATED: u64 = 1024 * 1024;
const MAX_NAME: usize = 120;
const REMEMBERED: usize = 20;
/// How long the service goes on repeating one push.
const REPEATED: Duration = Duration::from_secs(120);
/// The longest push that is kept for answering.
const LONGEST_PUSH: usize = 256 * 1024;
/// Teams stops ringing after about this long.
pub const RINGING: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ring {
    pub call: String,
    /// Who this invitation is to: a new one each time. A meeting is one call from start to end,
    /// and everyone who asks you to join it asks with a participant of their own.
    pub participant: Option<String>,
    /// The caller as the chat service knows people: their object id.
    pub from: Option<String>,
    pub name: String,
    /// The chat of a group call.
    pub chat: Option<String>,
    pub subject: Option<String>,
    pub video: bool,
    /// The push itself, which `tern-call` answers or declines with. Only one line.
    pub push: Option<String>,
}

fn text(value: &Value, pointer: &str) -> Option<String> {
    let text = value.pointer(pointer)?.as_str()?.trim();
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

/// An id, whole or not at all.
fn id(value: &Value, pointer: &str) -> Option<String> {
    let id = value.pointer(pointer)?.as_str()?;
    (!id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control)).then(|| id.to_owned())
}

fn inflated(bytes: &[u8]) -> Option<Value> {
    fn read(reader: impl Read) -> Option<Value> {
        serde_json::from_reader(reader.take(MAX_INFLATED)).ok()
    }
    read(ZlibDecoder::new(bytes))
        .or_else(|| read(DeflateDecoder::new(bytes)))
        .or_else(|| read(GzDecoder::new(bytes)))
}

/// Pushes already rung. The service repeats a push; a repeat is one to the same participant of the
/// same call. Someone asking you into a meeting a second time is not a repeat.
#[derive(Default)]
struct Heard(VecDeque<((String, Option<String>), Instant)>);

impl Heard {
    /// Whether this is the first time, and if so remembers it.
    fn first(&mut self, ring: &Ring, now: Instant) -> bool {
        self.0
            .retain(|(_, at)| now.saturating_duration_since(*at) < REPEATED);
        let key = (ring.call.clone(), ring.participant.clone());
        if self.0.iter().any(|(heard, _)| *heard == key) {
            return false;
        }
        self.0.push_back((key, now));
        if self.0.len() > REMEMBERED {
            self.0.pop_front();
        }
        true
    }
}

/// A call, if that is what a push is about. Why one does not ring goes to the log, with nothing
/// of the call itself: a missed call is otherwise not to be told from no call.
fn ring(body: &str) -> Option<Ring> {
    match heard(body) {
        Ok(ring) => Some(ring),
        Err(Unrung::Other) => None,
        Err(Unrung::Kind(kind)) => {
            tracing::info!(kind, "a push about calls of a kind that does not ring");
            None
        }
        Err(Unrung::Unread(kind, why)) => {
            tracing::warn!(
                kind,
                why,
                "a call's push could not be read, so it does not ring"
            );
            None
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Unrung {
    /// Not a push with a kind: no call.
    Other,
    Kind(u64),
    Unread(u64, &'static str),
}

fn heard(body: &str) -> Result<Ring, Unrung> {
    let push: Value = serde_json::from_str(body).map_err(|_| Unrung::Other)?;
    let kind = push
        .get("evt")
        .and_then(Value::as_u64)
        .ok_or(Unrung::Other)?;
    if !CALLS.contains(&kind) {
        return Err(Unrung::Kind(kind));
    }
    let unread = |why| Unrung::Unread(kind, why);
    let bytes = |key: &str| STANDARD.decode(push.get(key)?.as_str()?.trim()).ok();
    let payload: Value = match bytes("gp") {
        Some(plain) => serde_json::from_slice(&plain).map_err(|_| unread("gp is not JSON"))?,
        None => inflated(&bytes("cp").ok_or_else(|| unread("neither gp nor cp"))?)
            .ok_or_else(|| unread("cp is not compressed JSON"))?,
    };
    let from = id(&payload, "/callNotification/from/id").ok_or_else(|| unread("no caller id"))?;
    let call = id(&payload, "/debugContent/callId")
        .or_else(|| id(&payload, "/callNotification/links/attach"))
        .ok_or_else(|| unread("no call id"))?;
    Ok(Ring {
        call,
        participant: id(&payload, "/debugContent/participantId")
            .or_else(|| id(&payload, "/callNotification/to/participantId")),
        name: text(&payload, "/callNotification/from/displayName")
            .unwrap_or_else(|| "Someone".into()),
        from: from.strip_prefix("8:orgid:").map(str::to_ascii_lowercase),
        chat: id(&payload, "/groupChat/threadId"),
        subject: text(&payload, "/conversationInvitation/subject"),
        video: payload
            .pointer("/callNotification/callModalities")
            .and_then(Value::as_array)
            .is_some_and(|all| all.iter().any(|one| one == "Video")),
        push: (body.len() <= LONGEST_PUSH && !body.contains('\n')).then(|| body.to_owned()),
    })
}

/// The connection for calls is not the one the log calls Teams: it is told apart.
fn status(event: &RealtimeEvent) {
    let RealtimeEvent::Status(status) = event else {
        return;
    };
    match status.kind {
        StatusKind::Connected => tracing::info!("calls can ring"),
        StatusKind::Disconnected | StatusKind::Error => tracing::warn!(
            detail = status.detail,
            "calls cannot ring until their connection is back"
        ),
        StatusKind::MessageLoss => {}
    }
}

enum Command {
    Activity(bool),
    Stop(oneshot::Sender<()>),
}

pub struct Calls {
    commands: mpsc::UnboundedSender<Command>,
}

impl Calls {
    pub async fn start(
        session: &Session,
        host: Option<String>,
        active: bool,
        rings: mpsc::UnboundedSender<Ring>,
    ) -> Result<Calls, String> {
        let config = RealtimeConfig {
            host,
            discover_host: false,
            initially_active: active,
            native: true,
            ringable: true,
            forward_callbacks: true,
            ..RealtimeConfig::default()
        };
        let mut realtime = Realtime::start_with(session, config)
            .await
            .map_err(|error| error.to_string())?;
        let mut callbacks = realtime.take_callbacks().ok_or("no callbacks")?;
        let (commands, mut queue) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut heard = Heard::default();
            loop {
                tokio::select! {
                    // Messages come on the other connection.
                    event = realtime.recv() => match event {
                        Some(event) => status(&event),
                        None => {
                            tracing::warn!("calls will not ring: their connection ended");
                            return;
                        }
                    },
                    callback = callbacks.recv() => {
                        let Some(callback) = callback else { return };
                        let Some(ring) = ring(&callback.body) else { continue };
                        if !heard.first(&ring, Instant::now()) {
                            continue;
                        }
                        if rings.send(ring).is_err() {
                            return;
                        }
                    }
                    command = queue.recv() => match command {
                        Some(Command::Activity(active)) => realtime.set_activity(active),
                        Some(Command::Stop(done)) => {
                            realtime.stop().await;
                            let _ = done.send(());
                            return;
                        }
                        // Dropped.
                        None => return,
                    },
                }
            }
        });
        Ok(Calls { commands })
    }

    /// The same as on the other connection, or they would contradict each other.
    pub fn set_activity(&self, active: bool) {
        let _ = self.commands.send(Command::Activity(active));
    }

    pub async fn stop(self) {
        let (done, stopped) = oneshot::channel();
        if self.commands.send(Command::Stop(done)).is_ok() {
            let _ = stopped.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder, ZlibEncoder};
    use serde_json::json;
    use std::io::Write;

    fn payload() -> Value {
        json!({
            "callNotification": {
                "from": {"id": "8:orgid:ADA-1", "displayName": "Ada Quill"},
                "links": {"attach": "https://example.com/attach"},
                "callModalities": ["Audio", "Video"],
            },
            "debugContent": {"callId": "call-1"},
        })
    }

    fn push(kind: u64, key: &str, bytes: &[u8]) -> String {
        json!({"evt": kind, key: STANDARD.encode(bytes)}).to_string()
    }

    fn plain(payload: &Value) -> String {
        push(107, "gp", payload.to_string().as_bytes())
    }

    #[test]
    fn a_call_names_its_caller() {
        let ring = ring(&plain(&payload())).unwrap();
        assert_eq!(ring.call, "call-1");
        assert_eq!(ring.name, "Ada Quill");
        assert_eq!(ring.from.as_deref(), Some("ada-1"));
        assert_eq!(ring.chat, None);
        assert!(ring.video);
        assert_eq!(ring.push.as_deref(), Some(plain(&payload()).as_str()));
    }

    #[test]
    fn every_kind_of_compression_is_read() {
        let text = payload().to_string();
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::default());
        zlib.write_all(text.as_bytes()).unwrap();
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::default());
        deflate.write_all(text.as_bytes()).unwrap();
        let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
        gzip.write_all(text.as_bytes()).unwrap();
        for bytes in [
            zlib.finish().unwrap(),
            deflate.finish().unwrap(),
            gzip.finish().unwrap(),
        ] {
            assert!(ring(&push(109, "cp", &bytes)).is_some());
        }
    }

    #[test]
    fn a_group_call_has_its_chat() {
        let mut group = payload();
        group["groupChat"] = json!({"threadId": "19:g@thread.v2"});
        group["conversationInvitation"] = json!({"subject": "Harbour\u{7} launch"});
        let ring = ring(&plain(&group)).unwrap();
        assert_eq!(ring.chat.as_deref(), Some("19:g@thread.v2"));
        assert_eq!(ring.subject.as_deref(), Some("Harbour launch"));
    }

    #[test]
    fn anything_else_does_not_ring() {
        let mut nobody = payload();
        nobody["callNotification"]["from"] = json!({});
        for body in [
            "",
            "null",
            "{}",
            "{\"evt\":107}",
            "{\"evt\":107,\"gp\":\"!\"}",
            "{\"evt\":107,\"cp\":\"AAAA\"}",
            &plain(&nobody),
            &push(110, "gp", payload().to_string().as_bytes()),
        ] {
            assert_eq!(ring(body), None, "{body}");
        }
    }

    /// Someone in a meeting asks you to join it: the meeting's call, a participant of its own.
    fn invitation(participant: &str) -> String {
        let mut meeting = payload();
        meeting["debugContent"] = json!({"callId": "meeting-1", "participantId": participant});
        meeting["groupChat"] = json!({"threadId": "19:meeting_m@thread.v2"});
        meeting["conversationInvitation"] = json!({"isMultiParty": true, "subject": "Stand-up"});
        plain(&meeting)
    }

    #[test]
    fn being_asked_into_a_meeting_again_rings_again() {
        let mut heard = Heard::default();
        let now = Instant::now();
        let first = ring(&invitation("p-1")).unwrap();
        assert_eq!(first.call, "meeting-1");
        assert_eq!(first.participant.as_deref(), Some("p-1"));
        assert!(heard.first(&first, now));
        // The service repeats itself.
        assert!(!heard.first(&ring(&invitation("p-1")).unwrap(), now));
        // A colleague asks again from the roster, or the meeting calls you back in.
        assert!(heard.first(
            &ring(&invitation("p-2")).unwrap(),
            now + Duration::from_secs(40)
        ));
    }

    #[test]
    fn a_push_without_a_participant_is_a_repeat_only_for_a_while() {
        let mut heard = Heard::default();
        let now = Instant::now();
        let one = ring(&plain(&payload())).unwrap();
        assert_eq!(one.participant, None);
        assert!(heard.first(&one, now));
        assert!(!heard.first(&one, now + Duration::from_secs(60)));
        assert!(heard.first(&one, now + REPEATED + Duration::from_secs(1)));
    }

    #[test]
    fn the_participant_is_found_where_teams_puts_it() {
        let mut to = payload();
        to["callNotification"]["to"] = json!({"participantId": "p-9"});
        assert_eq!(
            ring(&plain(&to)).unwrap().participant.as_deref(),
            Some("p-9")
        );
    }

    #[test]
    fn why_a_push_does_not_ring_is_told() {
        let mut nobody = payload();
        nobody["callNotification"]["from"] = json!({});
        let mut no_call = payload();
        no_call["debugContent"] = json!({});
        no_call["callNotification"]["links"] = json!({});
        for (body, why) in [
            ("{}".to_owned(), Unrung::Other),
            ("[1]".to_owned(), Unrung::Other),
            (push(110, "gp", b"{}"), Unrung::Kind(110)),
            (
                "{\"evt\":107}".to_owned(),
                Unrung::Unread(107, "neither gp nor cp"),
            ),
            (
                "{\"evt\":109,\"gp\":\"IQ==\"}".to_owned(),
                Unrung::Unread(109, "gp is not JSON"),
            ),
            (
                "{\"evt\":107,\"cp\":\"AAAA\"}".to_owned(),
                Unrung::Unread(107, "cp is not compressed JSON"),
            ),
            (plain(&nobody), Unrung::Unread(107, "no caller id")),
            (plain(&no_call), Unrung::Unread(107, "no call id")),
        ] {
            assert_eq!(heard(&body).unwrap_err(), why, "{body}");
        }
    }

    #[test]
    fn a_bomb_is_not_inflated_to_the_end() {
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::best());
        zlib.write_all(b"\"").unwrap();
        for _ in 0..64 {
            zlib.write_all(&[b'a'; 65536]).unwrap();
        }
        zlib.write_all(b"\"").unwrap();
        assert_eq!(inflated(&zlib.finish().unwrap()), None);
    }
}
