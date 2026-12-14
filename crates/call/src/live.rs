//! Whether a meeting is going on in a chat, as Teams keeps it in the chat's properties: the
//! window shows a banner with Join while it is, and joining needs only the chat.

use calling::meeting::{LiveMeeting, live_meeting};
use serde_json::Value;
use session::{Request, Session};

/// A group or meeting chat, `19:…@thread.v2`, with nothing in it that could change the address.
pub fn is_chat(thread: &str) -> bool {
    thread
        .strip_prefix("19:")
        .and_then(|rest| rest.strip_suffix("@thread.v2"))
        .is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 200
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
}

/// Where the chat's properties are read, in the account's region.
pub fn address(region: &str, thread: &str) -> String {
    chatsvc::conversations::thread_url(region, thread)
}

/// The chat's own properties and its thread's, as one.
fn properties(body: &Value) -> Value {
    let mut merged = serde_json::Map::new();
    for key in ["properties", "threadProperties"] {
        if let Some(properties) = body.get(key).and_then(Value::as_object) {
            merged.extend(properties.clone());
        }
    }
    Value::Object(merged)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The meeting going on in `thread`, if one is.
pub fn read(thread: &str, body: &Value, now: i64) -> Option<LiveMeeting> {
    live_meeting(thread, &properties(body), now).filter(|meeting| meeting.is_running(now))
}

/// Asks Teams for the meeting going on in `thread`.
pub async fn meeting(
    session: &Session,
    region: &str,
    thread: &str,
) -> Result<Option<LiveMeeting>, String> {
    let response = session
        .send(
            Request::get(address(region, thread)),
            &calling::relay::ic3_scope(),
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok(read(thread, &response.body, now()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const NOW: i64 = 1_791_600_000;

    fn state(status: &str, expiration: i64) -> String {
        json!({
            "status": status,
            "expiration": expiration,
            "meetingInfo": {"organizerId": "org-1", "tenantId": "tenant-1"},
        })
        .to_string()
    }

    #[test]
    fn only_group_and_meeting_chats_are_asked_about() {
        assert!(is_chat("19:meeting_NzQ5-abc@thread.v2"));
        assert!(is_chat("19:a1b2.c_d@thread.v2"));
        for other in [
            "19:a_b@unq.gbl.spaces",
            "19:@thread.v2",
            "19:a/b@thread.v2",
            "19:a?b@thread.v2",
            "19:a%40b@thread.v2",
            "8:orgid:x",
            "19:abc@thread.tacv2",
        ] {
            assert!(!is_chat(other), "{other}");
        }
    }

    #[test]
    fn a_meeting_is_live_while_teams_says_so() {
        let thread = "19:meeting_x@thread.v2";
        let live = json!({"threadProperties": {
            "awareness_conversationLiveState_1": state("Active", NOW + 600),
        }});
        let meeting = read(thread, &live, NOW).expect("live");
        assert_eq!(meeting.thread_id, thread);
        assert!(meeting.target().is_some());
        let over = json!({"properties": {
            "awareness_conversationLiveState_1": state("Active", NOW - 1),
        }});
        assert!(read(thread, &over, NOW).is_none());
        let ended = json!({"threadProperties": {
            "awareness_conversationLiveState_1": state("Inactive", NOW + 600),
        }});
        assert!(read(thread, &ended, NOW).is_none());
        assert!(read(thread, &json!({}), NOW).is_none());
    }
}
