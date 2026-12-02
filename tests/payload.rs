mod common;

use common::*;
use laravel_notification_delivery::{
    ActionData, Channel, ChannelPreference, CoreChannel, GROUP_PREFIX, NotificationDefinition,
    PayloadData, group_key, same_channel,
};
use serde_json::{Map, Value, json};

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn values(channels: &[&'static dyn Channel]) -> Vec<&'static str> {
    channels.iter().map(|channel| channel.value()).collect()
}

fn invited() -> PayloadData {
    PayloadData::new("n.invited")
        .payload(object(json!({ "org": "Acme" })))
        .actions([ActionData::new("open")
            .payload(object(json!({ "id": 1 })))
            .label("action.open")])
}

#[test]
fn separates_what_is_stored_from_what_is_broadcast() {
    let payload = invited();
    assert_eq!(
        payload.to_stored_value(),
        json!({
            "name": "n.invited",
            "payload": { "org": "Acme" },
            "actions": [{ "name": "open", "payload": { "id": 1 }, "label": "action.open" }],
        })
    );

    let delivered = payload.for_delivery("42", true);
    assert_eq!(delivered.to_value()["publicId"], "42");
    assert_eq!(delivered.to_value()["announce"], true);
    assert_eq!(payload.public_id, None, "the original is left alone");
}

#[test]
fn round_trips_through_json() {
    let payload = invited().for_delivery("7", true);
    assert_eq!(PayloadData::from_value(&payload.to_value()), payload);
    assert_eq!(serde_json::to_value(&payload).unwrap(), payload.to_value());
    assert_eq!(
        serde_json::from_value::<PayloadData>(payload.to_value()).unwrap(),
        payload
    );
}

#[test]
fn survives_a_payload_that_lost_its_shape() {
    let payload = PayloadData::from_value(&json!({
        "name": 42,
        "payload": "nope",
        "actions": ["nope", { "name": "ok" }],
    }));
    assert_eq!(payload.name, "");
    assert!(payload.payload.is_empty());
    assert_eq!(payload.actions.len(), 1);
    assert_eq!(payload.actions[0].name, "ok");
    assert_eq!(
        PayloadData::from_value(&json!("not even an object")),
        PayloadData::default()
    );
}

#[test]
fn survives_an_action_that_lost_its_shape() {
    let action = ActionData::from_value(&json!({ "payload": "nope" }));
    assert_eq!(action.name, "");
    assert_eq!(action.label, "");
    assert!(action.payload.is_empty());
    assert_eq!(serde_json::to_value(&action).unwrap(), action.to_value());
}

#[test]
fn derives_a_definitions_channel_list_from_its_default_and_locked_lists() {
    let definition = NotificationDefinition::new()
        .default([&CoreChannel::Mail as &dyn Channel, &CoreChannel::Live])
        .locked([&CoreChannel::Inbox as &dyn Channel]);
    assert_eq!(values(&definition.channels()), ["inbox", "live", "mail"]);
    assert!(definition.knows(&CoreChannel::Mail));
    assert!(!definition.knows(&ExtraChannel::Push));
    assert!(definition.is_locked(&CoreChannel::Inbox));
    assert!(definition.is_default(&CoreChannel::Inbox));
    assert!(definition.is_default(&CoreChannel::Mail));
    assert!(definition.broadcast);
}

#[test]
fn lists_a_channel_named_in_both_lists_once() {
    let definition = NotificationDefinition::new()
        .default([&CoreChannel::Inbox as &dyn Channel, &CoreChannel::Mail])
        .locked([&CoreChannel::Inbox as &dyn Channel]);
    assert_eq!(values(&definition.channels()), ["inbox", "mail"]);
}

#[test]
fn takes_an_explicit_channel_list_that_is_wider_than_the_defaults() {
    let definition = NotificationDefinition::new()
        .locked([&CoreChannel::Inbox as &dyn Channel])
        .available([&CoreChannel::Inbox as &dyn Channel, &CoreChannel::Mail]);
    assert!(definition.knows(&CoreChannel::Mail));
    assert!(!definition.is_default(&CoreChannel::Mail));
}

#[test]
fn keeps_a_locked_channel_that_an_explicit_list_forgot_to_repeat() {
    let definition = NotificationDefinition::new()
        .locked([&CoreChannel::Inbox as &dyn Channel])
        .available([&CoreChannel::Mail as &dyn Channel]);
    assert_eq!(values(&definition.channels()), ["inbox", "mail"]);
    assert!(definition.knows(&CoreChannel::Inbox));
    assert!(!definition.is_default(&CoreChannel::Mail));
}

#[test]
fn knows_an_always_channel_that_an_explicit_list_leaves_out() {
    let definition = NotificationDefinition::new()
        .locked([&CoreChannel::Inbox as &dyn Channel])
        .available([&CoreChannel::Live as &dyn Channel])
        .always([&CoreChannel::Mail as &dyn Channel]);
    assert_eq!(values(&definition.channels()), ["inbox", "live", "mail"]);
    assert!(definition.is_default(&CoreChannel::Mail));
    assert_eq!(
        definition.default_preference(&CoreChannel::Mail),
        ChannelPreference::Always
    );
    assert_eq!(
        definition.default_preference(&CoreChannel::Live),
        ChannelPreference::Off
    );
}

#[test]
fn reads_a_default_without_always_as_when_away_or_as_on_for_a_channel_that_is_never_quiet() {
    let definition = NotificationDefinition::new()
        .default([&CoreChannel::Live as &dyn Channel, &CoreChannel::Mail])
        .locked([&CoreChannel::Inbox as &dyn Channel]);
    assert_eq!(
        definition.default_preference(&CoreChannel::Mail),
        ChannelPreference::WhenAway
    );
    assert_eq!(
        definition.default_preference(&CoreChannel::Live),
        ChannelPreference::On
    );
    assert_eq!(
        definition.default_preference(&CoreChannel::Inbox),
        ChannelPreference::On
    );
}

#[test]
fn reads_a_locked_quietable_channel_as_always() {
    let definition = NotificationDefinition::new().locked([&CoreChannel::Mail as &dyn Channel]);
    assert_eq!(
        definition.default_preference(&CoreChannel::Mail),
        ChannelPreference::Always
    );
}

#[test]
fn describes_the_core_channels() {
    assert!(!CoreChannel::Inbox.user_configurable());
    assert!(CoreChannel::Live.user_configurable());
    assert!(CoreChannel::Mail.user_configurable());
    assert!(!CoreChannel::Inbox.is_quietable());
    assert!(!CoreChannel::Live.is_quietable());
    assert!(CoreChannel::Mail.is_quietable());
    assert!(CoreChannel::Inbox.is_available_for(&Anonymous));
    assert!(CoreChannel::Live.is_available_for(&Anonymous));
    assert_eq!(values(CoreChannel::ALL), ["inbox", "live", "mail"]);
}

#[test]
fn tells_channels_apart_by_type_and_value() {
    assert!(same_channel(&CoreChannel::Mail, &CoreChannel::Mail));
    assert!(!same_channel(&CoreChannel::Mail, &CoreChannel::Live));
    // Same value, different channel: an application's channel never collides with a core one by
    // accident.
    assert!(!same_channel(
        &CoreChannel::Mail,
        &OverridingMailChannel::Mail
    ));
}

#[test]
fn reads_a_stored_row_as_the_preference_it_expresses() {
    let mail = &CoreChannel::Mail;
    let live = &CoreChannel::Live;
    assert_eq!(
        ChannelPreference::from_stored(false, Some(true), mail),
        ChannelPreference::Off
    );
    assert_eq!(
        ChannelPreference::from_stored(true, None, mail),
        ChannelPreference::WhenAway
    );
    assert_eq!(
        ChannelPreference::from_stored(true, Some(false), mail),
        ChannelPreference::WhenAway
    );
    assert_eq!(
        ChannelPreference::from_stored(true, Some(true), mail),
        ChannelPreference::Always
    );
    assert_eq!(
        ChannelPreference::from_stored(true, Some(true), live),
        ChannelPreference::On
    );
    assert_eq!(
        ChannelPreference::from_stored(false, None, live),
        ChannelPreference::Off
    );
}

#[test]
fn offers_each_channel_the_preferences_it_can_express() {
    use ChannelPreference::{Always, Off, On, WhenAway};
    assert_eq!(
        ChannelPreference::accepted_by(&CoreChannel::Mail),
        [Off, WhenAway, Always]
    );
    assert_eq!(
        ChannelPreference::accepted_by(&CoreChannel::Live),
        [Off, On]
    );
    assert!(Always.bypasses_suppression());
    assert!(!WhenAway.bypasses_suppression());
    assert!(!Off.delivers());
    assert!(On.delivers());
}

#[test]
fn parses_and_prints_a_preference_the_way_a_form_sends_it() {
    for preference in [
        ChannelPreference::Off,
        ChannelPreference::On,
        ChannelPreference::WhenAway,
        ChannelPreference::Always,
    ] {
        assert_eq!(
            preference.to_string().parse::<ChannelPreference>(),
            Ok(preference)
        );
        assert_eq!(
            serde_json::to_value(preference).unwrap(),
            json!(preference.value())
        );
    }
    assert!("sometimes".parse::<ChannelPreference>().is_err());
}

#[test]
fn keys_a_group_preference_with_a_prefix() {
    assert_eq!(GROUP_PREFIX, "group:");
    assert_eq!(group_key(&TestGroup::Organisation), "group:organisation");
}
