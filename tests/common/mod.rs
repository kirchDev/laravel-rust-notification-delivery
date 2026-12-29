//! The test application each test boots its own copy of, and the fixtures the tests share.
#![allow(dead_code)]

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::config::database::ConnectionConfig;
use laravel::db::DatabaseManager;
use laravel::foundation::ApplicationBuilder;
use laravel::mail::{Address, Message};
use laravel::model::model;
use laravel::notification::{self, Mail, Receives, ReceivesMail, Selected};
use laravel::testing::prelude::*;
use laravel_notification_delivery::{
    ActionData, BoxFuture, Channel, ChannelPreference, CoreChannel, Key, Notifiable,
    NotificationDefinition, NotificationDeliveryConfig, NotificationDeliveryServiceProvider,
    NotificationGroup, NotificationType, PayloadData, PreferenceTarget, SuppressionDecision,
    SuppressionPolicy, TypedNotification, delivers, model_key, model_type,
    update_notification_preference,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The recipient the tests notify.
#[model]
pub struct User {
    pub id: i64,
    pub name: Option<String>,
    pub email: Option<String>,
}

impl Notifiable for User {
    fn notifiable_type(&self) -> String {
        model_type::<Self>().to_owned()
    }

    fn notifiable_key(&self) -> Option<Key> {
        Some(model_key(self))
    }

    fn mail_address(&self) -> Option<Address> {
        self.email.as_deref().map(Address::new)
    }
}

impl ReceivesMail for User {
    fn mail_address(&self) -> Option<Address> {
        Notifiable::mail_address(self)
    }
}

impl Receives<Push> for User {
    fn route(&self) -> Option<String> {
        self.name.clone()
    }
}

/// A recipient keyed by UUID, under a morph type of its own.
#[model(morph = "member")]
pub struct Member {
    pub id: laravel::str::Uuid,
    pub email: String,
}

impl Notifiable for Member {
    fn notifiable_type(&self) -> String {
        model_type::<Self>().to_owned()
    }

    fn notifiable_key(&self) -> Option<Key> {
        Some(model_key(self))
    }

    fn mail_address(&self) -> Option<Address> {
        Some(Address::new(&self.email))
    }
}

impl ReceivesMail for Member {
    fn mail_address(&self) -> Option<Address> {
        Notifiable::mail_address(self)
    }
}

pub async fn make_member() -> laravel::Result<Member> {
    statement("CREATE TABLE IF NOT EXISTS members (id TEXT PRIMARY KEY, email TEXT NOT NULL)")
        .await?;
    Member::create()
        .email("member@example.com".to_owned())
        .await
}

/// A recipient that keeps a broadcast channel of its own.
pub struct BroadcastRoutingUser(pub User);

impl Notifiable for BroadcastRoutingUser {
    fn notifiable_type(&self) -> String {
        self.0.notifiable_type()
    }

    fn notifiable_key(&self) -> Option<Key> {
        self.0.notifiable_key()
    }

    fn receives_broadcast_notifications_on(&self) -> Vec<String> {
        vec![format!("inbox.{}", self.0.id), "support".to_owned()]
    }
}

/// A recipient that is not a model: an on-demand route.
pub struct Anonymous;

impl Notifiable for Anonymous {
    fn notifiable_type(&self) -> String {
        "anonymous".to_owned()
    }

    fn notifiable_key(&self) -> Option<Key> {
        None
    }
}

/// A push channel for Laravel for Rust to send through.
#[derive(Clone, Copy)]
pub struct Push;

#[notification::channel(name = "push")]
impl Push {
    async fn send(_device: String, _message: String) -> laravel::Result<()> {
        Ok(())
    }
}

/// An application channel next to the core ones. Available only to a user with a name, standing in
/// for "has a device registered".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtraChannel {
    Push,
}

impl Channel for ExtraChannel {
    fn value(&self) -> &'static str {
        "push"
    }

    fn user_configurable(&self) -> bool {
        true
    }

    fn is_quietable(&self) -> bool {
        true
    }

    fn is_available_for(&self, notifiable: &dyn Notifiable) -> bool {
        (notifiable as &dyn Any)
            .downcast_ref::<User>()
            .is_some_and(|user| user.name.as_deref().is_some_and(|name| !name.is_empty()))
    }

    fn sort_order(&self) -> i32 {
        30
    }
}

/// An application channel that shares its value with a core channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverridingMailChannel {
    Mail,
}

impl Channel for OverridingMailChannel {
    fn value(&self) -> &'static str {
        "mail"
    }

    fn user_configurable(&self) -> bool {
        true
    }

    fn is_quietable(&self) -> bool {
        true
    }

    fn is_available_for(&self, _: &dyn Notifiable) -> bool {
        true
    }

    fn sort_order(&self) -> i32 {
        99
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestGroup {
    Organisation,
}

impl NotificationGroup for TestGroup {
    fn value(&self) -> &'static str {
        "organisation"
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestNotificationType {
    Invited,
    Removed,
    Digest,
    OptIn,
}

impl TestNotificationType {
    pub const ALL: &'static [&'static dyn NotificationType] =
        &[&Self::Invited, &Self::Removed, &Self::Digest, &Self::OptIn];
}

impl NotificationType for TestNotificationType {
    fn value(&self) -> &'static str {
        match self {
            Self::Invited => "test.member.invited",
            Self::Removed => "test.member.removed",
            Self::Digest => "test.digest",
            Self::OptIn => "test.opt.in",
        }
    }

    fn group(&self) -> Option<&'static dyn NotificationGroup> {
        Some(&TestGroup::Organisation)
    }

    fn definition(&self) -> NotificationDefinition {
        match self {
            Self::Invited => NotificationDefinition::new()
                .default([&CoreChannel::Live as &dyn Channel, &CoreChannel::Mail])
                .locked([&CoreChannel::Inbox as &dyn Channel]),
            Self::Removed => {
                NotificationDefinition::new().locked([&CoreChannel::Inbox as &dyn Channel])
            }
            Self::Digest => NotificationDefinition::new()
                .default([&CoreChannel::Mail as &dyn Channel])
                .locked([&CoreChannel::Inbox as &dyn Channel])
                .broadcast(false),
            Self::OptIn => NotificationDefinition::new()
                .locked([&CoreChannel::Inbox as &dyn Channel])
                .available([&CoreChannel::Inbox as &dyn Channel, &CoreChannel::Mail]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecurityType {
    Alert,
}

impl NotificationType for SecurityType {
    fn value(&self) -> &'static str {
        "test.security.alert"
    }

    fn group(&self) -> Option<&'static dyn NotificationGroup> {
        Some(&TestGroup::Organisation)
    }

    fn definition(&self) -> NotificationDefinition {
        NotificationDefinition::new()
            .default([&CoreChannel::Live as &dyn Channel])
            .locked([&CoreChannel::Inbox as &dyn Channel])
            .always([&CoreChannel::Mail as &dyn Channel])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PushOnlyType {
    Alert,
}

impl NotificationType for PushOnlyType {
    fn value(&self) -> &'static str {
        "test.alert"
    }

    fn group(&self) -> Option<&'static dyn NotificationGroup> {
        Some(&TestGroup::Organisation)
    }

    fn definition(&self) -> NotificationDefinition {
        NotificationDefinition::new()
            .default([&ExtraChannel::Push as &dyn Channel])
            .locked([&CoreChannel::Inbox as &dyn Channel])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UngroupedType {
    Plain,
}

impl NotificationType for UngroupedType {
    fn value(&self) -> &'static str {
        "test.plain"
    }

    fn group(&self) -> Option<&'static dyn NotificationGroup> {
        None
    }

    fn definition(&self) -> NotificationDefinition {
        NotificationDefinition::new()
            .default([&CoreChannel::Mail as &dyn Channel])
            .locked([&CoreChannel::Inbox as &dyn Channel])
    }
}

/// Which fixture type a [`TestNotification`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Invited,
    Removed,
    Digest,
    OptIn,
    SecurityAlert,
    PushAlert,
    Plain,
}

impl Kind {
    pub fn notification_type(self) -> &'static dyn NotificationType {
        match self {
            Self::Invited => &TestNotificationType::Invited,
            Self::Removed => &TestNotificationType::Removed,
            Self::Digest => &TestNotificationType::Digest,
            Self::OptIn => &TestNotificationType::OptIn,
            Self::SecurityAlert => &SecurityType::Alert,
            Self::PushAlert => &PushOnlyType::Alert,
            Self::Plain => &UngroupedType::Plain,
        }
    }
}

/// One notification of any fixture type.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestNotification {
    pub kind: Kind,
    pub arguments: Map<String, Value>,
}

impl TypedNotification for TestNotification {
    fn notification_type(&self) -> &'static dyn NotificationType {
        self.kind.notification_type()
    }

    fn payload(&self, _: &dyn Notifiable) -> PayloadData {
        let mut action = Map::new();
        action.insert("id".to_owned(), json!(1));
        PayloadData::new(format!("notification.{}", self.notification_type().value()))
            .payload(self.arguments.clone())
            .actions([ActionData::new("open").payload(action).label("action.open")])
    }
}

#[laravel::notification]
impl TestNotification {
    /// The body is the language the message was built in.
    fn mail(&self, _: &User) -> Message {
        Message::new()
            .subject(format!("notification.{}", self.notification_type().value()))
            .text(laravel::lang::locale())
    }

    #[via(Push)]
    fn push(&self, _: &User) -> String {
        format!("notification.{}", self.notification_type().value())
    }

    fn channels(&self, user: &User, channels: &mut Selected<Self, User>) {
        if delivers(user, &CoreChannel::Mail) {
            channels.add(Mail);
        }
        if delivers(user, &ExtraChannel::Push) {
            channels.add(Push);
        }
    }
}

#[laravel::notification]
impl TestNotification {
    fn mail(&self, _: &Unsaved) -> Message {
        Message::new().subject(format!("notification.{}", self.notification_type().value()))
    }

    fn channels(&self, recipient: &Unsaved, channels: &mut Selected<Self, Unsaved>) {
        if delivers(recipient, &CoreChannel::Mail) {
            channels.add(Mail);
        }
    }
}

#[laravel::notification]
impl TestNotification {
    fn mail(&self, _: &Member) -> Message {
        Message::new().subject(format!("notification.{}", self.notification_type().value()))
    }

    fn channels(&self, member: &Member, channels: &mut Selected<Self, Member>) {
        if delivers(member, &CoreChannel::Mail) {
            channels.add(Mail);
        }
    }
}

impl ReceivesMail for Unsaved {
    fn mail_address(&self) -> Option<Address> {
        Notifiable::mail_address(self)
    }
}

pub fn notification_of(kind: Kind) -> TestNotification {
    TestNotification {
        kind,
        arguments: Map::new(),
    }
}

pub fn notification_with(kind: Kind, arguments: Value) -> TestNotification {
    TestNotification {
        kind,
        arguments: arguments.as_object().cloned().unwrap_or_default(),
    }
}

/// Counts how often gate 4 was asked, and always sends.
#[derive(Debug, Default)]
pub struct CountingSuppression {
    pub calls: AtomicUsize,
}

impl CountingSuppression {
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl SuppressionPolicy for CountingSuppression {
    fn decide<'a>(
        &'a self,
        _: &'a dyn Notifiable,
        _: &'a dyn NotificationType,
        _: &'a dyn Channel,
    ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Ok(SuppressionDecision::send()) })
    }
}

/// Holds every quietable channel back for two minutes.
#[derive(Debug, Default)]
pub struct DeferMail;

impl SuppressionPolicy for DeferMail {
    fn decide<'a>(
        &'a self,
        _: &'a dyn Notifiable,
        _: &'a dyn NotificationType,
        _: &'a dyn Channel,
    ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>> {
        Box::pin(async { Ok(SuppressionDecision::defer(120)) })
    }
}

/// Drops every quietable channel.
#[derive(Debug, Default)]
pub struct DropEverything;

impl SuppressionPolicy for DropEverything {
    fn decide<'a>(
        &'a self,
        _: &'a dyn Notifiable,
        _: &'a dyn NotificationType,
        _: &'a dyn Channel,
    ) -> BoxFuture<'a, laravel::Result<SuppressionDecision>> {
        Box::pin(async { Ok(SuppressionDecision::drop()) })
    }
}

/// One in-memory SQLite database for the whole test: a second connection would open a second,
/// empty database.
fn memory() -> ConnectionConfig {
    let mut connection = ConnectionConfig::new("sqlite::memory:");
    connection.max_connections = 1;
    connection.idle_timeout = None;
    connection.max_lifetime = None;
    connection
}

/// The test application without migrating its database, for tests about booting and schemas.
pub fn unmigrated() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_providers(|providers| {
            providers.add(NotificationDeliveryServiceProvider);
        })
        .with_config(|config, _| {
            config.database.default = "primary".into();
            config.database.add_connection("primary", memory());
            let delivery = config.section_mut::<NotificationDeliveryConfig>();
            delivery.types.extend(TestNotificationType::ALL);
            delivery
                .deferrable
                .add::<TestNotification, User>()
                .add::<TestNotification, Member>();
        })
}

pub fn configure() -> ApplicationBuilder {
    unmigrated().refresh_database()
}

/// `builder` with the package config changed by `change`.
pub fn changing(
    builder: ApplicationBuilder,
    change: impl FnOnce(&mut NotificationDeliveryConfig) + 'static,
) -> ApplicationBuilder {
    builder.with_config(move |config, _| change(config.section_mut::<NotificationDeliveryConfig>()))
}

/// `configure()` with the package config changed by `change`.
pub fn configure_with(
    change: impl FnOnce(&mut NotificationDeliveryConfig) + 'static,
) -> ApplicationBuilder {
    changing(configure(), change)
}

pub fn create() -> Application {
    configure().create()
}

/// The test application with `policy` answering gate 4.
pub fn with_policy(policy: Arc<dyn SuppressionPolicy>) -> Application {
    configure_with(move |config| config.suppression.policy = Some(policy)).create()
}

pub fn deferring() -> Application {
    with_policy(Arc::new(DeferMail))
}

pub fn dropping() -> Application {
    with_policy(Arc::new(DropEverything))
}

/// Run raw SQL on the default connection.
pub async fn statement(sql: impl Into<String>) -> laravel::Result<()> {
    laravel::resolve::<DatabaseManager>()
        .await?
        .default_connection()?
        .query(laravel::db::AssertSqlSafe(sql.into()))
        .statement()
        .await?;
    Ok(())
}

/// The names of the tables and indexes in the database.
pub async fn schema() -> laravel::Result<Vec<String>> {
    let rows = laravel::resolve::<DatabaseManager>()
        .await?
        .default_connection()?
        .query("SELECT name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name")
        .select()
        .await?;
    rows.iter().map(|row| row.try_get("name")).collect()
}

/// The host application's users table.
pub async fn users_table() -> laravel::Result<()> {
    statement("CREATE TABLE IF NOT EXISTS users (id INTEGER PRIMARY KEY, name TEXT, email TEXT)")
        .await
}

pub async fn make_user_named(email: &str, name: &str) -> laravel::Result<User> {
    users_table().await?;
    User::create()
        .name(Some(name.to_owned()))
        .email(Some(email.to_owned()))
        .await
}

pub async fn make_user() -> laravel::Result<User> {
    make_user_named("test@example.com", "Test").await
}

/// A user that was never saved: it has an address, and no key to store anything against.
pub struct Unsaved;

impl Notifiable for Unsaved {
    fn notifiable_type(&self) -> String {
        "user".to_owned()
    }

    fn notifiable_key(&self) -> Option<Key> {
        None
    }

    fn mail_address(&self) -> Option<Address> {
        Some(Address::new("ghost@example.com"))
    }
}

/// Store one preference through the action, so the cache is forgotten the way production forgets
/// it.
pub async fn store_preference(
    notifiable: &dyn Notifiable,
    target: PreferenceTarget<'_>,
    channel: &dyn Channel,
    preference: Option<ChannelPreference>,
) -> laravel::Result<()> {
    update_notification_preference(notifiable, target, channel, preference).await
}

pub fn of_type(notification_type: &'static dyn NotificationType) -> PreferenceTarget<'static> {
    PreferenceTarget::Type(notification_type)
}

pub fn of_group(group: &'static dyn NotificationGroup) -> PreferenceTarget<'static> {
    PreferenceTarget::Group(group)
}

/// How many rows `table` holds.
pub async fn count(table: &str) -> laravel::Result<u64> {
    laravel::db::table(table).count().await
}

/// Store a notification row behind the package's back, read or unread.
pub async fn stored_notification(
    user: &User,
    notification_type: &str,
    read: bool,
) -> laravel::Result<()> {
    let row = laravel::db::Values::new()
        .set("notifiable_type", "user")
        .set("notifiable_id", user.id)
        .set("type", notification_type.to_owned())
        .set("payload", laravel::db::Value::json(json!({})))
        .set("read_at", read.then(laravel::now))
        .set("created_at", laravel::now())
        .set("updated_at", laravel::now());
    laravel::db::table("delivered_notifications")
        .insert(row)
        .await?;
    Ok(())
}

/// The job that delivers `kind` to `user` on `channel` once its hold expires.
pub fn held(
    user: &User,
    kind: Kind,
    channel: &dyn Channel,
) -> laravel_notification_delivery::DeliverDeferredNotification {
    laravel_notification_delivery::DeliverDeferredNotification::new(
        &notification_of(kind),
        user,
        channel,
    )
    .expect("a registered pair")
}

/// Store a notification `age_days` old behind the package's back, read `read_age_days` ago or
/// unread.
pub async fn stored_aged(
    user: &User,
    notification_type: &str,
    age_days: i64,
    read_age_days: Option<i64>,
) -> laravel::Result<()> {
    use laravel::time::ToSpan;
    let created = laravel::now().checked_sub(age_days.days())?;
    let read_at = match read_age_days {
        Some(days) => Some(laravel::now().checked_sub(days.days())?),
        None => None,
    };
    let row = laravel::db::Values::new()
        .set("notifiable_type", "user")
        .set("notifiable_id", user.id)
        .set("type", notification_type.to_owned())
        .set(
            "payload",
            laravel::db::Value::json(json!({ "name": notification_type })),
        )
        .set("read_at", read_at)
        .set("created_at", created.clone())
        .set("updated_at", created);
    laravel::db::table("delivered_notifications")
        .insert(row)
        .await?;
    Ok(())
}

/// The types of every stored notification, in insertion order.
pub async fn stored_types() -> laravel::Result<Vec<String>> {
    laravel::db::table("delivered_notifications")
        .order_by(laravel::db::col("id").asc())
        .pluck::<String>("type")
        .await
}
