use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    equipment::attributes::{EquipmentStatus, Manufacturer},
    error::Error,
    home_assistant::HomeAssistantReference,
    models::{ItemId, Spec, text, url},
};

pub mod attributes;
pub mod source;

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
#[serde(transparent)]
pub struct EquipmentProductId(ItemId);

impl AsRef<str> for EquipmentProductId {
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct EquipmentLocation(String);

impl TryFrom<String> for EquipmentLocation {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        text(&value, 200)?;
        Ok(Self(value))
    }
}

impl From<EquipmentLocation> for String {
    fn from(location: EquipmentLocation) -> Self {
        location.0
    }
}

impl AsRef<str> for EquipmentLocation {
    fn as_ref(&self) -> &str {
        &self.0
    }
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
#[schemars(rename = "EquipmentResource")]
pub struct EquipmentResource<Link = String> {
    #[serde(default)]
    pub kind: ResourceKind,
    pub label: String,
    pub url: Link,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "EquipmentDetails", bound = "Link: JsonSchema + Serialize")]
#[serde(bound(deserialize = "Link: Deserialize<'de>"))]
pub struct EquipmentDetails<Link = String> {
    pub name: String,
    pub category: Option<String>,
    pub location: Option<EquipmentLocation>,
    pub manufacturer: Option<Manufacturer>,
    pub model: Option<String>,
    pub serial: Option<String>,
    #[serde(default, deserialize_with = "EquipmentStatus::deserialize_nullable")]
    pub status: EquipmentStatus,
    /// This unit's physical parent in the equipment catalog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_of: Option<EquipmentId>,
    #[serde(default)]
    pub specs: Vec<Spec>,
    #[serde(default)]
    pub resources: Vec<EquipmentResource<Link>>,
    pub reorder_url: Option<Link>,
    #[serde(default)]
    pub home_assistant: Vec<HomeAssistantReference>,
}

impl EquipmentDetails {
    fn validate(&self) -> Result<(), Error> {
        text(&self.name, 200)?;
        for value in [&self.category, &self.model, &self.serial]
            .into_iter()
            .flatten()
        {
            text(value, 200)?;
        }
        if self.home_assistant.len() > 100 {
            return Err(Error::Invalid(
                "equipment permits at most 100 Home Assistant links",
            ));
        }
        if self.home_assistant.iter().collect::<BTreeSet<_>>().len() != self.home_assistant.len() {
            return Err(Error::Invalid(
                "equipment Home Assistant links must be unique",
            ));
        }
        validate_resources(&self.specs, &self.resources, self.reorder_url.as_deref())
    }

    pub(crate) fn validate_manufacturer(&self) -> Result<(), Error> {
        if let Some(manufacturer) = &self.manufacturer {
            manufacturer.validate_known()?;
        }
        Ok(())
    }
}

fn validate_resources(
    specs: &[Spec],
    resources: &[EquipmentResource],
    reorder_url: Option<&str>,
) -> Result<(), Error> {
    if specs.len() > 100 || resources.len() > 100 {
        return Err(Error::Invalid(
            "equipment permits at most 100 specifications or resources",
        ));
    }
    for spec in specs {
        text(&spec.label, 100)?;
        text(&spec.value, 500)?;
    }
    for resource in resources {
        text(&resource.label, 100)?;
        url(&resource.url)?;
    }
    if let Some(reorder_url) = reorder_url {
        url(reorder_url)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "Link: Deserialize<'de>"))]
#[schemars(rename = "EquipmentProduct", bound = "Link: JsonSchema + Serialize")]
pub struct EquipmentProduct<Link = String> {
    pub id: EquipmentProductId,
    pub name: String,
    pub category: Option<String>,
    pub manufacturer: Option<Manufacturer>,
    pub model: Option<String>,
    #[serde(default)]
    pub specs: Vec<Spec>,
    #[serde(default)]
    pub resources: Vec<EquipmentResource<Link>>,
    pub reorder_url: Option<Link>,
    pub photo_sha256: Option<PhotoDigest>,
}

impl EquipmentProduct {
    fn validate(&self) -> Result<(), Error> {
        text(&self.name, 200)?;
        for field in [&self.category, &self.model].into_iter().flatten() {
            text(field, 200)?;
        }
        if let Some(manufacturer) = &self.manufacturer {
            manufacturer.validate_known()?;
        }
        validate_resources(&self.specs, &self.resources, self.reorder_url.as_deref())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "EquipmentOverrides")]
pub struct EquipmentOverrides<Link = String> {
    pub specs: Option<Vec<Spec>>,
    pub resources: Option<Vec<EquipmentResource<Link>>>,
    pub reorder_url: Option<Link>,
    pub photo_sha256: Option<PhotoDigest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[serde(bound(deserialize = "Link: Deserialize<'de>"))]
#[schemars(rename = "EquipmentInput", bound = "Link: JsonSchema + Serialize")]
pub struct EquipmentInput<Link = String> {
    pub id: EquipmentId,
    #[serde(flatten)]
    pub details: EquipmentDetails<Link>,
    #[serde(default)]
    pub item_ids: Vec<ItemId>,
    pub photo_sha256: Option<PhotoDigest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_id: Option<EquipmentProductId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<EquipmentOverrides<Link>>,
}

impl EquipmentInput {
    pub fn validate(&mut self) -> Result<(), Error> {
        self.details.validate()?;
        if self.details.part_of.as_ref() == Some(&self.id) {
            return Err(Error::Invalid("equipment cannot be its own parent"));
        }
        if self.item_ids.len() > 100 {
            return Err(Error::Invalid("equipment permits at most 100 linked tasks"));
        }
        self.item_ids.sort_unstable();
        if self.item_ids.windows(2).any(|ids| ids[0] == ids[1]) {
            return Err(Error::Invalid("equipment task links must be unique"));
        }
        Ok(())
    }

    pub(crate) fn own_photo(&self) -> Option<&PhotoDigest> {
        self.photo_sha256
            .as_ref()
            .or_else(|| self.overrides.as_ref()?.photo_sha256.as_ref())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Equipment {
    #[serde(flatten)]
    pub input: EquipmentInput,
    pub revision: i64,
    pub catalog_owned: bool,
    pub catalog_archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<EquipmentProduct>,
}

impl Equipment {
    pub(crate) fn omit_product(&mut self) {
        self.input.product_id = None;
        self.product = None;
    }

    pub(crate) fn present(mut self) -> Self {
        if let Some(product) = &self.product {
            let unit = &mut self.input;
            unit.details.category.clone_from(&product.category);
            unit.details.manufacturer.clone_from(&product.manufacturer);
            unit.details.model.clone_from(&product.model);
            let overrides = unit.overrides.take().unwrap_or_default();
            unit.details.specs = overrides.specs.unwrap_or_else(|| product.specs.clone());
            unit.details.resources = overrides
                .resources
                .unwrap_or_else(|| product.resources.clone());
            unit.details.reorder_url = overrides
                .reorder_url
                .or_else(|| product.reorder_url.clone());
            unit.photo_sha256 = overrides
                .photo_sha256
                .or_else(|| product.photo_sha256.clone());
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EquipmentCatalog {
    pub equipment: Vec<EquipmentInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub products: Vec<EquipmentProduct>,
}

impl EquipmentCatalog {
    pub fn validate(&mut self) -> Result<(), Error> {
        if !(1..=250).contains(&self.equipment.len()) {
            return Err(Error::Invalid("equipment import requires 1 to 250 records"));
        }
        if self.products.len() > self.equipment.len() {
            return Err(Error::Invalid(
                "equipment products must have at least one unit",
            ));
        }
        let products: BTreeMap<_, _> = self
            .products
            .iter()
            .map(|product| (&product.id, product))
            .collect();
        if products.len() != self.products.len() {
            return Err(Error::Invalid(
                "equipment catalog contains a repeated product ID",
            ));
        }
        for product in &self.products {
            product.validate()?;
        }
        let mut used_products = BTreeSet::new();
        let mut parents = BTreeMap::new();
        for input in &mut self.equipment {
            input.validate()?;
            input.details.validate_manufacturer()?;
            if parents.insert(&input.id, &input.details.part_of).is_some() {
                return Err(Error::Invalid("equipment import contains a repeated ID"));
            }
            if let Some(id) = &input.product_id {
                if !products.contains_key(id) {
                    return Err(Error::Invalid(
                        "an equipment unit refers to an undefined product",
                    ));
                }
                let details = &input.details;
                if details.category.is_some()
                    || details.manufacturer.is_some()
                    || details.model.is_some()
                    || !details.specs.is_empty()
                    || !details.resources.is_empty()
                    || details.reorder_url.is_some()
                    || input.photo_sha256.is_some()
                {
                    return Err(Error::Invalid(
                        "put shared equipment fields on the product and unit-specific values in overrides",
                    ));
                }
                if let Some(overrides) = &input.overrides {
                    validate_resources(
                        overrides.specs.as_deref().unwrap_or_default(),
                        overrides.resources.as_deref().unwrap_or_default(),
                        overrides.reorder_url.as_deref(),
                    )?;
                }
                used_products.insert(id.clone());
            } else if input.overrides.is_some() {
                return Err(Error::Invalid("equipment overrides require a product ID"));
            }
        }
        for parent in parents.values().filter_map(|parent| parent.as_ref()) {
            match parents.get(parent) {
                None => {
                    return Err(Error::Invalid(
                        "an equipment parent is missing from the catalog",
                    ));
                }
                Some(parent) if parent.is_some() => {
                    return Err(Error::Invalid("equipment groups cannot be nested"));
                }
                Some(_) => {}
            }
        }
        if used_products.len() != self.products.len() {
            return Err(Error::Invalid(
                "equipment products must have at least one unit",
            ));
        }
        Ok(())
    }

    pub(crate) fn products_by_id(&self) -> BTreeMap<&EquipmentProductId, &EquipmentProduct> {
        self.products
            .iter()
            .map(|product| (&product.id, product))
            .collect()
    }

    pub fn photo_digests(&self) -> BTreeSet<&PhotoDigest> {
        self.equipment
            .iter()
            .filter_map(EquipmentInput::own_photo)
            .chain(
                self.products
                    .iter()
                    .filter_map(|product| product.photo_sha256.as_ref()),
            )
            .collect()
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
