use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    error::Error,
    home_assistant::HomeAssistantReference,
    models::{ItemId, Spec, text, url},
};

pub const MAX_PHOTO_BYTES: usize = 5 * 1024 * 1024;
pub(crate) const MAX_PHOTO_EDGE: u32 = 1024;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(transparent)]
pub struct EquipmentId(ItemId);

impl TryFrom<String> for EquipmentId {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        ItemId::try_from(value).map(Self)
    }
}

impl AsRef<str> for EquipmentId {
    fn as_ref(&self) -> &str {
        self.0.as_ref()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct PhotoDigest(String);

impl TryFrom<String> for PhotoDigest {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() != 64
            || !value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("photo SHA-256 must contain 64 lowercase hexadecimal characters");
        }
        Ok(Self(value))
    }
}

impl From<PhotoDigest> for String {
    fn from(value: PhotoDigest) -> Self {
        value.0
    }
}

impl AsRef<str> for PhotoDigest {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentStatus {
    Installed,
    Owned,
    Ordered,
    Retired,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Manual,
    Reorder,
    #[default]
    Reference,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EquipmentResource {
    #[serde(default)]
    pub kind: ResourceKind,
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EquipmentDetails {
    pub name: String,
    pub category: Option<String>,
    pub location: Option<String>,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub serial: Option<String>,
    pub status: Option<EquipmentStatus>,
    #[serde(default)]
    pub specs: Vec<Spec>,
    #[serde(default)]
    pub resources: Vec<EquipmentResource>,
    pub reorder_url: Option<String>,
    #[serde(default)]
    pub home_assistant: Vec<HomeAssistantReference>,
}

impl EquipmentDetails {
    fn validate(&self) -> Result<(), Error> {
        text(&self.name, 200)?;
        for value in [
            &self.category,
            &self.location,
            &self.manufacturer,
            &self.model,
            &self.serial,
        ]
        .into_iter()
        .flatten()
        {
            text(value, 200)?;
        }
        if self.specs.len() > 100 || self.resources.len() > 100 || self.home_assistant.len() > 100 {
            return Err(Error::Invalid(
                "equipment permits at most 100 specifications, resources, or Home Assistant links",
            ));
        }
        if self.home_assistant.iter().collect::<BTreeSet<_>>().len() != self.home_assistant.len() {
            return Err(Error::Invalid(
                "equipment Home Assistant links must be unique",
            ));
        }
        for spec in &self.specs {
            text(&spec.label, 100)?;
            text(&spec.value, 500)?;
        }
        for resource in &self.resources {
            text(&resource.label, 100)?;
            url(&resource.url)?;
        }
        if let Some(reorder_url) = &self.reorder_url {
            url(reorder_url)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EquipmentInput {
    pub id: EquipmentId,
    #[serde(flatten)]
    pub details: EquipmentDetails,
    #[serde(default)]
    pub item_ids: Vec<ItemId>,
    pub photo_sha256: Option<PhotoDigest>,
}

impl EquipmentInput {
    pub fn validate(&mut self) -> Result<(), Error> {
        self.details.validate()?;
        if self.item_ids.len() > 100 {
            return Err(Error::Invalid("equipment permits at most 100 linked tasks"));
        }
        self.item_ids.sort_unstable();
        if self.item_ids.windows(2).any(|ids| ids[0] == ids[1]) {
            return Err(Error::Invalid("equipment task links must be unique"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Equipment {
    #[serde(flatten)]
    pub input: EquipmentInput,
    pub revision: i64,
    pub catalog_owned: bool,
    pub catalog_archived: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EquipmentCatalog {
    pub equipment: Vec<EquipmentInput>,
}

impl EquipmentCatalog {
    pub fn validate(&mut self) -> Result<(), Error> {
        if !(1..=250).contains(&self.equipment.len()) {
            return Err(Error::Invalid("equipment import requires 1 to 250 records"));
        }
        let mut ids = BTreeSet::new();
        for input in &mut self.equipment {
            input.validate()?;
            if !ids.insert(input.id.clone()) {
                return Err(Error::Invalid("equipment import contains a repeated ID"));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EquipmentImport {
    pub catalog: EquipmentCatalog,
    pub archive_missing: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EquipmentImportApply {
    pub input: EquipmentImport,
    pub preview_token: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentImportAction {
    Create,
    Update,
    Archive,
    Unchanged,
    Conflict,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EquipmentImportEntry {
    pub id: EquipmentId,
    pub action: EquipmentImportAction,
    pub revision: Option<i64>,
    pub missing_tasks: Vec<ItemId>,
    pub app_owned_conflict: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EquipmentImportPlan {
    pub applicable: bool,
    pub preview_token: String,
    pub equipment: Vec<EquipmentImportEntry>,
    pub missing_photos: Vec<PhotoDigest>,
}

pub fn photo_digest(bytes: &[u8]) -> Result<PhotoDigest, Error> {
    // Check the dimensions, chunk boundaries, and integrity before retaining
    // an immutable image. The HTTP handler serves PNG with sniffing disabled.
    let [
        137,
        80,
        78,
        71,
        13,
        10,
        26,
        10,
        0,
        0,
        0,
        13,
        73,
        72,
        68,
        82,
        w1,
        w2,
        w3,
        w4,
        h1,
        h2,
        h3,
        h4,
        ..,
    ] = bytes
    else {
        return Err(Error::Invalid("the equipment photo must be a PNG"));
    };
    if !(45..=MAX_PHOTO_BYTES).contains(&bytes.len())
        || ![
            u32::from_be_bytes([*w1, *w2, *w3, *w4]),
            u32::from_be_bytes([*h1, *h2, *h3, *h4]),
        ]
        .into_iter()
        .all(|edge| (1..=MAX_PHOTO_EDGE).contains(&edge))
        || !png_chunk_crc_matches(&bytes[12..33])
        || !png_chunks_are_complete(&bytes[33..])
    {
        return Err(Error::Invalid(
            "the equipment photo is incomplete or exceeds its limit",
        ));
    }
    Ok(PhotoDigest(hex_bytes(&Sha256::digest(bytes))))
}

fn png_chunks_are_complete(mut bytes: &[u8]) -> bool {
    let mut pixels = false;
    while let [n1, n2, n3, n4, kind @ ..] = bytes {
        let length = u32::from_be_bytes([*n1, *n2, *n3, *n4]) as usize;
        let Some((chunk, remaining)) = kind.split_at_checked(length.saturating_add(8)) else {
            return false;
        };
        if !png_chunk_crc_matches(chunk) {
            return false;
        }
        match &chunk[..4] {
            b"IDAT" => pixels |= length > 0,
            // Keep private photos free of location and text metadata. Browser
            // canvas and prepared product images don't need these chunks.
            b"IHDR" | b"eXIf" | b"tEXt" | b"zTXt" | b"iTXt" => return false,
            b"IEND" => return pixels && length == 0 && remaining.is_empty(),
            _ => {}
        }
        bytes = remaining;
    }
    false
}

fn png_chunk_crc_matches(chunk: &[u8]) -> bool {
    let Some((data, expected)) = chunk.split_last_chunk::<4>() else {
        return false;
    };
    // PNG uses CRC-32/ISO-HDLC over the chunk type and data.
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0_u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc == u32::from_be_bytes(*expected)
}

pub(crate) fn hex_bytes(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
