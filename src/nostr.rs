use std::collections::{HashMap, HashSet};
use std::time::Duration;

use nostr_sdk::ToBech32;
use tokio::sync::{broadcast, mpsc};

use crate::app::{NetworkEvent, Note, Person};
use crate::storage::AppConfig;

pub struct NetworkHandle {
    command_tx: mpsc::UnboundedSender<NetworkCommand>,
    join_handle: tokio::task::JoinHandle<()>,
}

enum NetworkCommand {
    Refresh,
    Publish(String),
    SetFollowing(Vec<String>),
    LoadThread(Vec<String>),
    Shutdown,
}

impl NetworkHandle {
    pub fn spawn(config: AppConfig, event_tx: mpsc::UnboundedSender<NetworkEvent>) -> Self {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let join_handle = tokio::spawn(async move {
            if let Err(error) = run_network(config, event_tx.clone(), command_rx).await {
                let _ = event_tx.send(NetworkEvent::Error(error.to_string()));
            }
        });
        Self {
            command_tx,
            join_handle,
        }
    }

    pub fn refresh(&self) {
        let _ = self.command_tx.send(NetworkCommand::Refresh);
    }

    pub fn publish(&self, text: String) {
        let _ = self.command_tx.send(NetworkCommand::Publish(text));
    }

    pub fn set_following(&self, pubkeys: Vec<String>) {
        let _ = self.command_tx.send(NetworkCommand::SetFollowing(pubkeys));
    }

    /// Request a thread fetch. The network task aborts any prior
    /// in-flight thread fetch before starting this one, so navigating
    /// to a different thread cancels stale work.
    pub fn load_thread(&self, missing_event_ids: Vec<String>) {
        let _ = self
            .command_tx
            .send(NetworkCommand::LoadThread(missing_event_ids));
    }

    pub async fn shutdown(self) {
        let _ = self.command_tx.send(NetworkCommand::Shutdown);
        let _ = self.join_handle.await;
    }
}

async fn run_network(
    config: AppConfig,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
    mut command_rx: mpsc::UnboundedReceiver<NetworkCommand>,
) -> anyhow::Result<()> {
    use nostr_sdk::prelude::*;

    let secret = config
        .secret_key
        .clone()
        .ok_or_else(|| anyhow::anyhow!("missing secret key"))?;
    let keys = Keys::parse(&secret)?;
    let my_public_key = keys.public_key();

    let client = Client::new(keys.clone());
    let mut known_names: HashMap<PublicKey, String> = HashMap::new();

    let _ = event_tx.send(NetworkEvent::Status(String::from(
        "Connecting to relays...",
    )));
    for relay in &config.relays {
        client.add_relay(relay).await?;
    }

    let mut notifications = client.notifications();
    client.connect().await;

    // Tracks the in-flight ad-hoc thread fetch so a new request can
    // abort the previous one. We never join the prior handle: aborting
    // is enough because the spawned task only sends events back through
    // event_tx.
    let mut current_thread_load: Option<tokio::task::AbortHandle> = None;

    let _ = event_tx.send(NetworkEvent::Identity {
        public_key: my_public_key.to_bech32()?,
    });

    let initial_notes = fetch_recent_notes(&client, my_public_key, &mut known_names).await?;
    let _ = event_tx.send(NetworkEvent::Notes(initial_notes));
    let (following, followers) = fetch_people(&client, my_public_key, &mut known_names).await?;
    let _ = event_tx.send(NetworkEvent::People {
        following,
        followers,
    });

    let live_filter = Filter::new()
        .kind(Kind::TextNote)
        .since(Timestamp::now())
        .limit(0);
    client.subscribe(live_filter, None).await?;

    loop {
        tokio::select! {
            command = command_rx.recv() => {
                match command {
                    Some(NetworkCommand::Refresh) => {
                        let _ = event_tx.send(NetworkEvent::Status(String::from("Refreshing timeline and people...")));
                        match fetch_recent_notes(&client, my_public_key, &mut known_names).await {
                            Ok(notes) => {
                                let _ = event_tx.send(NetworkEvent::Notes(notes));
                            }
                            Err(error) => {
                                let _ = event_tx.send(NetworkEvent::Error(format!("refresh failed: {error}")));
                            }
                        }
                        match fetch_people(&client, my_public_key, &mut known_names).await {
                            Ok((following, followers)) => {
                                let _ = event_tx.send(NetworkEvent::People {
                                    following,
                                    followers,
                                });
                            }
                            Err(error) => {
                                let _ = event_tx.send(NetworkEvent::Error(format!("people refresh failed: {error}")));
                            }
                        }
                    }
                    Some(NetworkCommand::Publish(text)) => {
                        let builder = EventBuilder::text_note(text);
                        match client.send_event_builder(builder).await {
                            Ok(_) => {
                                let _ = event_tx.send(NetworkEvent::Published);
                                match fetch_recent_notes(&client, my_public_key, &mut known_names).await {
                                    Ok(notes) => {
                                        let _ = event_tx.send(NetworkEvent::Notes(notes));
                                    }
                                    Err(error) => {
                                        let _ = event_tx.send(NetworkEvent::Error(format!("refresh after publish failed: {error}")));
                                    }
                                }
                            }
                            Err(error) => {
                                let _ = event_tx.send(NetworkEvent::Error(format!("publish failed: {error}")));
                            }
                        }
                    }
                    Some(NetworkCommand::SetFollowing(pubkeys)) => {
                        let _ = event_tx.send(NetworkEvent::Status(String::from("Publishing updated follow list...")));
                        match set_following(&client, &pubkeys, my_public_key, &mut known_names).await {
                            Ok((following, followers)) => {
                                let _ = event_tx.send(NetworkEvent::People {
                                    following,
                                    followers,
                                });
                                let _ = event_tx.send(NetworkEvent::Status(String::from("Follow list updated.")));
                            }
                            Err(error) => {
                                let _ = event_tx.send(NetworkEvent::Error(format!("follow update failed: {error}")));
                            }
                        }
                    }
                    Some(NetworkCommand::LoadThread(ids)) => {
                        if let Some(handle) = current_thread_load.take() {
                            handle.abort();
                        }
                        let event_ids: Vec<EventId> = ids
                            .iter()
                            .filter_map(|id| EventId::parse(id).ok())
                            .collect();
                        if event_ids.is_empty() {
                            continue;
                        }
                        let client_clone = client.clone();
                        let tx = event_tx.clone();
                        let names_snapshot = known_names.clone();
                        let pk = my_public_key;
                        let join = tokio::spawn(async move {
                            let filter = Filter::new().ids(event_ids);
                            match client_clone
                                .fetch_events(filter, Duration::from_secs(8))
                                .await
                            {
                                Ok(events) => {
                                    for event in events {
                                        if event.kind != Kind::TextNote {
                                            continue;
                                        }
                                        if let Ok(Some(note)) =
                                            note_from_event(&event, pk, &names_snapshot)
                                        {
                                            let _ = tx.send(NetworkEvent::Note(note));
                                        }
                                    }
                                }
                                Err(error) => {
                                    let _ = tx.send(NetworkEvent::Error(format!(
                                        "thread load failed: {error}"
                                    )));
                                }
                            }
                        });
                        current_thread_load = Some(join.abort_handle());
                    }
                    Some(NetworkCommand::Shutdown) | None => {
                        if let Some(handle) = current_thread_load.take() {
                            handle.abort();
                        }
                        client.shutdown().await;
                        break;
                    }
                }
            }
            notification = notifications.recv() => {
                match notification {
                    Ok(RelayPoolNotification::Event { event, .. }) if event.kind == Kind::TextNote => {
                        if !known_names.contains_key(&event.pubkey) {
                            let _ = load_author_names(&client, [event.pubkey], &mut known_names).await;
                        }
                        match note_from_event(&event, my_public_key, &known_names) {
                            Ok(Some(note)) => {
                                let _ = event_tx.send(NetworkEvent::Note(note));
                            }
                            Ok(None) => {}
                            Err(error) => {
                                let _ = event_tx.send(NetworkEvent::Error(format!("note decode failed: {error}")));
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        let _ = event_tx.send(NetworkEvent::Status(format!(
                            "Missed {skipped} relay notifications. Press r to refresh."
                        )));
                    }
                    Err(broadcast::error::RecvError::Closed) => {
                        let _ = event_tx.send(NetworkEvent::Error(String::from("relay notification stream closed")));
                        break;
                    }
                }
            }
        }
    }

    Ok(())
}

async fn fetch_recent_notes(
    client: &nostr_sdk::Client,
    my_public_key: nostr_sdk::PublicKey,
    known_names: &mut HashMap<nostr_sdk::PublicKey, String>,
) -> anyhow::Result<Vec<Note>> {
    use nostr_sdk::prelude::*;

    let filter = Filter::new()
        .kind(Kind::TextNote)
        .since(Timestamp::now() - Duration::from_secs(60 * 60 * 24))
        .limit(200);
    let events = client.fetch_events(filter, Duration::from_secs(10)).await?;

    let authors: HashSet<PublicKey> = events.iter().map(|event| event.pubkey).collect();
    load_author_names(client, authors, known_names).await?;

    let mut notes = Vec::new();
    for event in events {
        if let Some(note) = note_from_event(&event, my_public_key, known_names)? {
            notes.push(note);
        }
    }
    Ok(notes)
}

async fn load_author_names<I>(
    client: &nostr_sdk::Client,
    authors: I,
    known_names: &mut HashMap<nostr_sdk::PublicKey, String>,
) -> anyhow::Result<()>
where
    I: IntoIterator<Item = nostr_sdk::PublicKey>,
{
    use nostr_sdk::prelude::*;

    let authors: Vec<PublicKey> = authors
        .into_iter()
        .filter(|author| !known_names.contains_key(author))
        .collect();
    if authors.is_empty() {
        return Ok(());
    }

    let filter = Filter::new().authors(authors).kind(Kind::Metadata);
    let events = client.fetch_events(filter, Duration::from_secs(5)).await?;
    for event in events {
        let metadata = Metadata::from_json(&event.content)?;
        if let Some(name) = metadata
            .display_name
            .clone()
            .or_else(|| metadata.name.clone())
        {
            known_names.insert(event.pubkey, name);
        }
    }
    Ok(())
}

async fn fetch_people(
    client: &nostr_sdk::Client,
    my_public_key: nostr_sdk::PublicKey,
    known_names: &mut HashMap<nostr_sdk::PublicKey, String>,
) -> anyhow::Result<(Vec<Person>, Vec<Person>)> {
    use nostr_sdk::prelude::*;

    let following_contacts = client.get_contact_list(Duration::from_secs(10)).await?;
    let following_pubkeys: Vec<PublicKey> = following_contacts
        .iter()
        .map(|contact| contact.public_key)
        .collect();
    load_author_names(client, following_pubkeys.clone(), known_names).await?;

    let followers_filter = Filter::new()
        .kind(Kind::ContactList)
        .pubkey(my_public_key)
        .limit(400);
    let follower_events = client
        .fetch_events(followers_filter, Duration::from_secs(10))
        .await?;
    let follower_pubkeys: HashSet<PublicKey> = follower_events
        .into_iter()
        .map(|event| event.pubkey)
        .filter(|pubkey| *pubkey != my_public_key)
        .collect();
    load_author_names(client, follower_pubkeys.iter().copied(), known_names).await?;

    let mut following = following_pubkeys
        .into_iter()
        .map(|pubkey| person_from_pubkey(pubkey, known_names))
        .collect::<anyhow::Result<Vec<_>>>()?;
    sort_people(&mut following);

    let mut followers = follower_pubkeys
        .into_iter()
        .map(|pubkey| person_from_pubkey(pubkey, known_names))
        .collect::<anyhow::Result<Vec<_>>>()?;
    sort_people(&mut followers);

    Ok((following, followers))
}

async fn set_following(
    client: &nostr_sdk::Client,
    pubkeys: &[String],
    my_public_key: nostr_sdk::PublicKey,
    known_names: &mut HashMap<nostr_sdk::PublicKey, String>,
) -> anyhow::Result<(Vec<Person>, Vec<Person>)> {
    use nostr_sdk::prelude::*;

    let contacts = pubkeys
        .iter()
        .map(|pubkey| PublicKey::parse(pubkey).map(Contact::new))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let builder = EventBuilder::contact_list(contacts);
    client.send_event_builder(builder).await?;

    fetch_people(client, my_public_key, known_names).await
}

fn note_from_event(
    event: &nostr_sdk::Event,
    my_public_key: nostr_sdk::PublicKey,
    known_names: &HashMap<nostr_sdk::PublicKey, String>,
) -> anyhow::Result<Option<Note>> {
    if !is_timeline_note_content(&event.content) {
        return Ok(None);
    }

    let thread_references = thread_references_from_event(event);

    Ok(Some(Note {
        id: event.id.to_string(),
        author_pubkey: event.pubkey.to_bech32()?,
        author_name: known_names.get(&event.pubkey).cloned(),
        created_at: event.created_at.as_secs(),
        content: event.content.clone(),
        mine: event.pubkey == my_public_key,
        reply_to_id: thread_references.reply_to_id,
        thread_root_id: thread_references.root_id,
    }))
}

fn is_timeline_note_content(content: &str) -> bool {
    let trimmed = content.trim();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return true;
    }

    let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) else {
        return true;
    };

    match value {
        serde_json::Value::Object(map) => match map.get("type") {
            Some(serde_json::Value::Number(number)) => number.as_u64() == Some(1),
            Some(serde_json::Value::String(value)) => value == "1",
            _ => false,
        },
        _ => false,
    }
}

#[derive(Default)]
struct ThreadReferences {
    root_id: Option<String>,
    reply_to_id: Option<String>,
}

fn thread_references_from_event(event: &nostr_sdk::Event) -> ThreadReferences {
    use nostr_sdk::prelude::{Marker, TagStandard};

    let mut root_id = None;
    let mut reply_to_id = None;
    let mut unmarked_event_ids = Vec::new();

    for tag in event.tags.iter() {
        let Some(TagStandard::Event {
            event_id, marker, ..
        }) = tag.as_standardized()
        else {
            continue;
        };

        match marker {
            Some(Marker::Root) => root_id = Some(event_id.to_string()),
            Some(Marker::Reply) => reply_to_id = Some(event_id.to_string()),
            _ => unmarked_event_ids.push(event_id.to_string()),
        }
    }

    if reply_to_id.is_none() {
        reply_to_id = unmarked_event_ids.last().cloned();
    }

    if root_id.is_none() {
        root_id = if unmarked_event_ids.len() > 1 {
            unmarked_event_ids.first().cloned()
        } else {
            reply_to_id.clone()
        };
    }

    ThreadReferences {
        root_id,
        reply_to_id,
    }
}

fn person_from_pubkey(
    pubkey: nostr_sdk::PublicKey,
    known_names: &HashMap<nostr_sdk::PublicKey, String>,
) -> anyhow::Result<Person> {
    Ok(Person {
        pubkey: pubkey.to_bech32()?,
        name: known_names.get(&pubkey).cloned(),
    })
}

fn sort_people(people: &mut [Person]) {
    people.sort_by(|left, right| {
        left.label()
            .to_ascii_lowercase()
            .cmp(&right.label().to_ascii_lowercase())
            .then_with(|| left.pubkey.cmp(&right.pubkey))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_root_and_reply_from_marker_tags() {
        use nostr_sdk::prelude::*;

        let root = EventBuilder::text_note("root")
            .sign_with_keys(&Keys::generate())
            .expect("root event");
        let reply = EventBuilder::text_note_reply("reply", &root, None, None)
            .sign_with_keys(&Keys::generate())
            .expect("reply event");
        let nested_reply = EventBuilder::text_note_reply("nested", &reply, Some(&root), None)
            .sign_with_keys(&Keys::generate())
            .expect("nested reply event");

        let references = thread_references_from_event(&nested_reply);

        assert_eq!(
            references.root_id.as_deref(),
            Some(root.id.to_string().as_str())
        );
        assert_eq!(
            references.reply_to_id.as_deref(),
            Some(reply.id.to_string().as_str())
        );
    }

    #[test]
    fn falls_back_to_legacy_unmarked_event_tags() {
        use nostr_sdk::prelude::*;

        let root = EventBuilder::text_note("root")
            .sign_with_keys(&Keys::generate())
            .expect("root event");
        let reply = EventBuilder::text_note("reply")
            .tag(Tag::event(root.id))
            .sign_with_keys(&Keys::generate())
            .expect("reply event");
        let nested_reply = EventBuilder::new(Kind::TextNote, "nested")
            .tags([Tag::event(root.id), Tag::event(reply.id)])
            .sign_with_keys(&Keys::generate())
            .expect("nested reply event");

        let direct_references = thread_references_from_event(&reply);
        assert_eq!(
            direct_references.root_id.as_deref(),
            Some(root.id.to_string().as_str())
        );
        assert_eq!(
            direct_references.reply_to_id.as_deref(),
            Some(root.id.to_string().as_str())
        );

        let nested_references = thread_references_from_event(&nested_reply);
        assert_eq!(
            nested_references.root_id.as_deref(),
            Some(root.id.to_string().as_str())
        );
        assert_eq!(
            nested_references.reply_to_id.as_deref(),
            Some(reply.id.to_string().as_str())
        );
    }

    #[test]
    fn filters_structured_json_without_type_one() {
        assert!(is_timeline_note_content("hello world"));
        assert!(is_timeline_note_content(r#"{"type":1,"content":"hello"}"#));
        assert!(is_timeline_note_content(
            r#"{"type":"1","content":"hello"}"#
        ));
        assert!(!is_timeline_note_content(
            r#"{"type":"zone_presence","zone":"abc"}"#
        ));
        assert!(!is_timeline_note_content(r#"{"content":"missing type"}"#));
        assert!(!is_timeline_note_content(r#"[1,2,3]"#));
    }
}
