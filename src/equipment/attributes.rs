//! Equipment attributes with stable string representations in catalogs and stored records.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{error::Error, models::text};

macro_rules! manufacturers {
    ($($variant:ident => $name:literal $(| $alias:literal)*),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
        pub enum KnownManufacturer {
            $(#[serde(rename = $name)] $variant),+
        }

        impl KnownManufacturer {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            fn from_label(value: &str) -> Option<Self> {
                $(if value.eq_ignore_ascii_case($name) $(|| value.eq_ignore_ascii_case($alias))* {
                    return Some(Self::$variant);
                })+
                None
            }
        }

        impl AsRef<str> for KnownManufacturer {
            fn as_ref(&self) -> &str {
                match self { $(Self::$variant => $name),+ }
            }
        }
    };
}

manufacturers! {
    Apc => "APC",
    Aqara => "Aqara",
    Apollo => "Apollo",
    Apple => "Apple" | "Apple Inc.",
    Axiom => "Axiom",
    Best => "BEST",
    BalsamHill => "Balsam Hill",
    Bosch => "Bosch",
    Brother => "Brother",
    Canon => "Canon",
    Carrier => "Carrier",
    Chamberlain => "Chamberlain",
    Daikin => "Daikin",
    Dell => "Dell",
    Dyson => "Dyson",
    EcoFlow => "EcoFlow",
    Ecobee => "ecobee",
    Electrolux => "Electrolux",
    Epson => "Epson",
    EveSystems => "Eve Systems",
    Formlabs => "Formlabs",
    Frigidaire => "Frigidaire",
    GeAppliances => "GE Appliances",
    Goodman => "Goodman",
    GoodmanDaikin => "Goodman / Daikin",
    Google => "Google",
    Hp => "HP" | "Hewlett-Packard" | "HP Inc.",
    Hpe => "Hewlett Packard Enterprise" | "HPE",
    Honeywell => "Honeywell",
    Intel => "Intel",
    Kitchenaid => "KitchenAid",
    Kohler => "Kohler",
    Lg => "LG" | "LG Electronics",
    LaCornue => "La Cornue",
    Lenovo => "Lenovo",
    LiftMaster => "LiftMaster",
    LiftMasterChamberlain => "LiftMaster / Chamberlain",
    LinkTap => "LinkTap",
    Lutron => "Lutron",
    Maytag => "Maytag",
    Miele => "Miele",
    MitsubishiElectric => "Mitsubishi Electric",
    Moen => "Moen",
    Noritz => "Noritz",
    Olimex => "Olimex",
    Panasonic => "Panasonic",
    Pentair => "Pentair",
    Philips => "Philips",
    Puragain => "Puragain",
    Rachio => "Rachio",
    Rheem => "Rheem",
    Ring => "Ring",
    Rinnai => "Rinnai",
    Rivian => "Rivian",
    Samsung => "Samsung",
    Scotsman => "Scotsman",
    Shelly => "Shelly",
    Siemens => "Siemens",
    Sony => "Sony",
    Starlink => "Starlink",
    SubZero => "Sub-Zero",
    Tesla => "Tesla",
    Trane => "Trane",
    Ubiquiti => "Ubiquiti" | "Ubiquiti Networks",
    WeatherFlow => "WeatherFlow",
    Whirlpool => "Whirlpool",
    Whynter => "Whynter",
    Wolf => "Wolf",
    Ratgdo => "ratgdo",
}

/// Preserve manufacturer names that predate the catalog's closed vocabulary.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(try_from = "String")]
pub struct Manufacturer(#[schemars(with = "String")] ManufacturerName);

#[derive(Clone, Debug, PartialEq, Eq)]
enum ManufacturerName {
    Known(KnownManufacturer),
    Legacy(String),
}

impl From<KnownManufacturer> for Manufacturer {
    fn from(value: KnownManufacturer) -> Self {
        Self(ManufacturerName::Known(value))
    }
}

impl TryFrom<String> for Manufacturer {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        text(&value, 200)?;
        Ok(Self(match KnownManufacturer::from_label(&value) {
            Some(known) => ManufacturerName::Known(known),
            None => ManufacturerName::Legacy(value),
        }))
    }
}

impl Manufacturer {
    /// New catalog entries must select a supported manufacturer.
    pub fn validate_known(&self) -> Result<(), Error> {
        match self.0 {
            ManufacturerName::Known(_) => Ok(()),
            ManufacturerName::Legacy(_) => Err(Error::Invalid("unknown equipment manufacturer")),
        }
    }
}

impl AsRef<str> for Manufacturer {
    fn as_ref(&self) -> &str {
        match &self.0 {
            ManufacturerName::Known(known) => known.as_ref(),
            ManufacturerName::Legacy(value) => value,
        }
    }
}

impl Serialize for Manufacturer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_ref())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EquipmentStatus {
    #[default]
    #[serde(alias = "installed", alias = "owned", alias = "ordered")]
    Current,
    Retired,
}

impl EquipmentStatus {
    pub fn deserialize_nullable<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        Ok(Option::<Self>::deserialize(deserializer)?.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn manufacturer_choices_round_trip_to_distinct_wire_strings() {
        let mut labels = BTreeSet::new();
        for choice in KnownManufacturer::ALL {
            let label = choice.as_ref();
            assert!(labels.insert(label.to_ascii_lowercase()));
            let wire = serde_json::to_string(choice).unwrap();
            let brand: Manufacturer = serde_json::from_str(&wire).unwrap();
            brand.validate_known().unwrap();
            assert_eq!(serde_json::to_string(&brand).unwrap(), wire);
            assert_eq!(brand.as_ref(), label);
        }
    }

    #[test]
    fn unambiguous_aliases_resolve_without_claiming_other_brands() {
        for alias in ["HP", "hp", "Hewlett-Packard", "HP Inc."] {
            let brand = Manufacturer::try_from(alias.to_owned()).unwrap();
            brand.validate_known().unwrap();
            assert_eq!(brand.as_ref(), "HP");
        }
        let enterprise = Manufacturer::try_from("HPE".to_owned()).unwrap();
        enterprise.validate_known().unwrap();
        assert_eq!(enterprise.as_ref(), "Hewlett Packard Enterprise");
    }

    #[test]
    fn old_custom_names_survive_reads_and_are_excluded_from_new_catalogs() {
        let wire = r#""Atelier Équipement""#;
        let brand: Manufacturer = serde_json::from_str(wire).unwrap();
        assert_eq!(serde_json::to_string(&brand).unwrap(), wire);
        assert!(brand.validate_known().is_err());
        assert!(serde_json::from_str::<Manufacturer>(r#"" ""#).is_err());
        assert!(serde_json::from_str::<Manufacturer>(r#"{"Bosch":null}"#).is_err());
        assert!(Manufacturer::try_from("b".repeat(201)).is_err());
    }

    #[test]
    fn legacy_lifecycle_normalizes_without_reactivating_retired_equipment() {
        for value in [
            r#""installed""#,
            r#""ordered""#,
            r#""owned""#,
            r#""current""#,
        ] {
            let status: EquipmentStatus = serde_json::from_str(value).unwrap();
            assert_eq!(status, EquipmentStatus::Current);
            assert_eq!(serde_json::to_string(&status).unwrap(), r#""current""#);
        }
        let retired: EquipmentStatus = serde_json::from_str(r#""retired""#).unwrap();
        assert_eq!(retired, EquipmentStatus::Retired);
        assert_eq!(serde_json::to_string(&retired).unwrap(), r#""retired""#);
        assert!(serde_json::from_str::<EquipmentStatus>(r#""unknown""#).is_err());
    }
}
