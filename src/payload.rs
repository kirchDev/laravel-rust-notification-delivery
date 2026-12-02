use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// One actionable button on a notification: what it does, with what, and what it is called.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ActionData {
    /// The action key the frontend dispatches on.
    pub name: String,
    /// Arguments for it.
    pub payload: Map<String, Value>,
    /// A translation key, not a rendered string: the inbox translates in the frontend, so a
    /// language switch takes effect without a reload.
    pub label: String,
}

impl ActionData {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn payload(mut self, payload: Map<String, Value>) -> Self {
        self.payload = payload;
        self
    }

    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Read an action back from JSON, keeping whatever still has the right shape: a stored row
    /// outlives the code that wrote it.
    #[must_use]
    pub fn from_value(value: &Value) -> Self {
        Self {
            name: string(value, "name"),
            payload: object(value, "payload"),
            label: string(value, "label"),
        }
    }

    #[must_use]
    pub fn to_value(&self) -> Value {
        json!({ "name": self.name, "payload": self.payload, "label": self.label })
    }
}

/// The body of a notification: a translation key, its arguments, and its actions.
///
/// Not a rendered string: the inbox translates in the frontend, so a language switch takes effect
/// without a reload, while mail translates server-side in the recipient's locale. Same key on
/// both sides.
///
/// Two fields are not stored with the row, because they are facts about one delivery rather than
/// about the notification:
///
/// - `public_id` is the stored row's key, so a frontend can merge a live message with the list it
///   already loaded instead of showing the same notification twice.
/// - `announce` is the gate chain's verdict for [`CoreChannel::Live`](crate::CoreChannel::Live):
///   whether this one should interrupt with a toast, or only update the bell.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PayloadData {
    pub name: String,
    pub payload: Map<String, Value>,
    pub actions: Vec<ActionData>,
    #[serde(rename = "publicId")]
    pub public_id: Option<String>,
    pub announce: bool,
}

impl PayloadData {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn payload(mut self, payload: Map<String, Value>) -> Self {
        self.payload = payload;
        self
    }

    #[must_use]
    pub fn actions(mut self, actions: impl IntoIterator<Item = ActionData>) -> Self {
        self.actions = actions.into_iter().collect();
        self
    }

    /// The same payload as one concrete delivery: identified, and told whether to interrupt.
    #[must_use]
    pub fn for_delivery(&self, public_id: impl Into<String>, announce: bool) -> Self {
        Self {
            public_id: Some(public_id.into()),
            announce,
            ..self.clone()
        }
    }

    /// Read a payload back from JSON, keeping whatever still has the right shape: a stored row
    /// outlives the code that wrote it.
    #[must_use]
    pub fn from_value(value: &Value) -> Self {
        Self {
            name: string(value, "name"),
            payload: object(value, "payload"),
            actions: value
                .get("actions")
                .and_then(Value::as_array)
                .map(|actions| {
                    actions
                        .iter()
                        .filter(|action| action.is_object())
                        .map(ActionData::from_value)
                        .collect()
                })
                .unwrap_or_default(),
            public_id: value
                .get("publicId")
                .and_then(Value::as_str)
                .map(str::to_owned),
            announce: value
                .get("announce")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    /// What the row stores: the notification itself, without the two per-delivery fields. The
    /// public id is the row's own key, and `announce` describes a moment that has passed by the
    /// time anyone reads the row back.
    #[must_use]
    pub fn to_stored_value(&self) -> Value {
        json!({
            "name": self.name,
            "payload": self.payload,
            "actions": self.actions.iter().map(ActionData::to_value).collect::<Vec<_>>(),
        })
    }

    /// The whole payload, as the broadcast carries it.
    #[must_use]
    pub fn to_value(&self) -> Value {
        let mut value = self.to_stored_value();
        value["publicId"] = self.public_id.clone().map_or(Value::Null, Value::String);
        value["announce"] = Value::Bool(self.announce);
        value
    }
}

fn string(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn object(value: &Value, key: &str) -> Map<String, Value> {
    value
        .get(key)
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}
