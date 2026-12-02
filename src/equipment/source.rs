use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Deserializer};

use crate::{
    equipment::{
        EquipmentCatalog, EquipmentDetails, EquipmentInput, EquipmentLocation, EquipmentOverrides,
        EquipmentProduct, EquipmentResource,
    },
    error::Error,
    models::{ItemId, url},
};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(transparent)]
struct LinkId(ItemId);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkDeclaration {
    id: LinkId,
    url: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkReference {
    #[serde(rename = "ref")]
    id: LinkId,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Link {
    Inline(String),
    Reference(LinkReference),
}

/// Private file format accepted by the CLI. Only the resolved catalog goes to the service.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EquipmentCatalogSource {
    equipment: Vec<EquipmentInput<Link>>,
    #[serde(default)]
    products: Vec<EquipmentProduct<Link>>,
    #[serde(default)]
    links: Vec<LinkDeclaration>,
    #[serde(default, deserialize_with = "declared_locations")]
    locations: Option<Vec<EquipmentLocation>>,
}

fn declared_locations<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<EquipmentLocation>>, D::Error> {
    Vec::deserialize(deserializer).map(Some)
}

impl EquipmentCatalogSource {
    pub fn resolve(self) -> Result<EquipmentCatalog, Error> {
        if let Some(locations) = &self.locations {
            let declared: BTreeSet<_> = locations.iter().collect();
            if declared.len() != locations.len() {
                return Err(Error::Invalid(
                    "equipment catalog contains a repeated location",
                ));
            }
            for location in self
                .equipment
                .iter()
                .filter_map(|unit| unit.details.location.as_ref())
            {
                if !declared.contains(location) {
                    return Err(Error::Invalid(
                        "an equipment location is missing from the catalog vocabulary",
                    ));
                }
            }
        }
        let links = Links::new(&self.links)?;
        let mut catalog = EquipmentCatalog {
            equipment: self
                .equipment
                .into_iter()
                .map(|unit| links.unit(unit))
                .collect::<Result<_, _>>()?,
            products: self
                .products
                .into_iter()
                .map(|product| links.product(product))
                .collect::<Result<_, _>>()?,
        };
        catalog.validate()?;
        Ok(catalog)
    }
}

struct Links<'a>(BTreeMap<&'a LinkId, &'a str>);

impl<'a> Links<'a> {
    fn new(declarations: &'a [LinkDeclaration]) -> Result<Self, Error> {
        let mut links = BTreeMap::new();
        let mut urls = BTreeSet::new();
        for declaration in declarations {
            url(&declaration.url)?;
            if links
                .insert(&declaration.id, declaration.url.as_str())
                .is_some()
            {
                return Err(Error::Invalid(
                    "equipment catalog contains a repeated link ID",
                ));
            }
            if !urls.insert(&declaration.url) {
                return Err(Error::Invalid(
                    "equipment catalog declares the same link URL more than once",
                ));
            }
        }
        Ok(Self(links))
    }

    fn resolve(&self, link: Link) -> Result<String, Error> {
        match link {
            Link::Inline(url) => Ok(url),
            Link::Reference(reference) => self
                .0
                .get(&reference.id)
                .map(|url| (*url).to_owned())
                .ok_or(Error::Invalid(
                    "an equipment link reference is missing from the catalog",
                )),
        }
    }

    fn optional(&self, link: Option<Link>) -> Result<Option<String>, Error> {
        link.map(|link| self.resolve(link)).transpose()
    }

    fn resources(
        &self,
        resources: Vec<EquipmentResource<Link>>,
    ) -> Result<Vec<EquipmentResource>, Error> {
        resources
            .into_iter()
            .map(|resource| {
                Ok(EquipmentResource {
                    kind: resource.kind,
                    label: resource.label,
                    url: self.resolve(resource.url)?,
                })
            })
            .collect()
    }

    fn unit(&self, unit: EquipmentInput<Link>) -> Result<EquipmentInput, Error> {
        let details = unit.details;
        Ok(EquipmentInput {
            id: unit.id,
            details: EquipmentDetails {
                name: details.name,
                category: details.category,
                location: details.location,
                manufacturer: details.manufacturer,
                model: details.model,
                serial: details.serial,
                status: details.status,
                part_of: details.part_of,
                specs: details.specs,
                resources: self.resources(details.resources)?,
                reorder_url: self.optional(details.reorder_url)?,
                home_assistant: details.home_assistant,
            },
            item_ids: unit.item_ids,
            photo_sha256: unit.photo_sha256,
            product_id: unit.product_id,
            overrides: unit
                .overrides
                .map(|overrides| self.overrides(overrides))
                .transpose()?,
        })
    }

    fn overrides(&self, overrides: EquipmentOverrides<Link>) -> Result<EquipmentOverrides, Error> {
        Ok(EquipmentOverrides {
            specs: overrides.specs,
            resources: overrides
                .resources
                .map(|resources| self.resources(resources))
                .transpose()?,
            reorder_url: self.optional(overrides.reorder_url)?,
            photo_sha256: overrides.photo_sha256,
        })
    }

    fn product(&self, product: EquipmentProduct<Link>) -> Result<EquipmentProduct, Error> {
        Ok(EquipmentProduct {
            id: product.id,
            name: product.name,
            category: product.category,
            manufacturer: product.manufacturer,
            model: product.model,
            specs: product.specs,
            resources: self.resources(product.resources)?,
            reorder_url: self.optional(product.reorder_url)?,
            photo_sha256: product.photo_sha256,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected(source: &str, error: &'static str) {
        let result = serde_json::from_str::<EquipmentCatalogSource>(source)
            .unwrap()
            .resolve();
        assert!(
            matches!(result, Err(Error::Invalid(actual)) if actual == error),
            "{result:?}"
        );
    }

    #[test]
    fn source_requires_exact_vocabulary_members_and_unique_declarations() {
        rejected(
            r#"{"equipment":[{"id":"system","name":"System","location":"Example room"}],"locations":["Example Room"]}"#,
            "an equipment location is missing from the catalog vocabulary",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System"}],"locations":["Example Room","Example Room"]}"#,
            "equipment catalog contains a repeated location",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System","reorder_url":{"ref":"missing"}}]}"#,
            "an equipment link reference is missing from the catalog",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System"}],"links":[{"id":"shared","url":"https://example.com/manual"},{"id":"shared","url":"https://example.com/other"}]}"#,
            "equipment catalog contains a repeated link ID",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System"}],"links":[{"id":"shared","url":"https://example.com/manual"},{"id":"other","url":"https://example.com/manual"}]}"#,
            "equipment catalog declares the same link URL more than once",
        );
        assert!(serde_json::from_str::<EquipmentCatalogSource>(
            r#"{"equipment":[{"id":"system","name":"System","reorder_url":{"ref":"shared","url":"https://example.com/unexpected"}}]}"#,
        ).is_err());
        assert!(
            serde_json::from_str::<EquipmentCatalogSource>(
                r#"{"equipment":[{"id":"system","name":"System"}],"locations":null}"#,
            )
            .is_err()
        );
    }

    #[test]
    fn source_rejects_missing_self_nested_and_cyclic_physical_parents() {
        rejected(
            r#"{"equipment":[{"id":"system","name":"System","part_of":"missing"}]}"#,
            "an equipment parent is missing from the catalog",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System","part_of":"system"}]}"#,
            "equipment cannot be its own parent",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System","part_of":"bundle"},{"id":"bundle","name":"Bundle","part_of":"assembly"},{"id":"assembly","name":"Assembly"}]}"#,
            "equipment groups cannot be nested",
        );
        rejected(
            r#"{"equipment":[{"id":"system","name":"System","part_of":"bundle"},{"id":"bundle","name":"Bundle","part_of":"system"}]}"#,
            "equipment groups cannot be nested",
        );
    }
}
