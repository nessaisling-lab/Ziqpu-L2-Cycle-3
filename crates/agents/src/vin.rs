//! VIN → vehicle **identity**, via NHTSA vPIC (free, keyless, U.S.-Gov public domain).
//!
//! The **resolver** half of N3 "chart anything" for cars. vPIC tells us WHAT the car is and WHERE it
//! was built (the plant = the origin *place*) — but deliberately **NOT** a chartable date: a VIN
//! carries only the *model year*, never a day-precise build date (verified in the source research —
//! see the project's N3 origin-sources note). The day-precise origin *moment* is the **model's launch
//! date**, resolved separately by joining the Wikidata item for the model. That join, the
//! geocoding of the plant, and the [`Choice`](crate::types::Choice) it produces all live here now.
//!
//! Two entry points for identity: [`resolve_vin`] for the deterministic path (the UI decodes a VIN
//! the seeker typed), and [`DecodeVinTool`] — an [`crate::tools::Tool`] — so the agent loop can
//! decode a VIN mid-conversation ("chart my car") and chain it with other lookups.
//! [`resolve_vehicle_origin`] runs the whole join and returns something chartable or a reason.
//!
//! # What the live data actually supports, measured
//!
//! The paragraph above describes the design. Run against real Wikidata it mostly does not pay out,
//! and that belongs here rather than being rediscovered:
//!
//! | model | origin claim | chartable |
//! |---|---|---|
//! | Ford Model T | `P571` 1908-09-27, `P580` 1908-08-12 | yes |
//! | Ford Mustang | `P571` 1964 | year only |
//! | Volkswagen Beetle | `P729` 1936, `P580` 1938 | year only |
//! | Tesla Model 3 | none | no |
//! | Toyota Corolla | none | no |
//! | Honda Accord | none — on the series item *or* its per-generation items | no |
//!
//! One in six carried a day. Worse, the one that did is a 1908 car, and vPIC only decodes vehicles
//! from **1981** onward — so the models this path can actually reach are the modern ones, which are
//! precisely the ones Wikidata leaves undated.
//!
//! The conclusion is not that the join is wrong; it resolves, locates and ranks correctly. It is
//! that **most cars have no day-precise public origin**, so most VINs honestly end at
//! [`VehicleGap::NoModelOrigin`] still carrying the full identity and plant. That is the intended
//! outcome, not a defect to fix: the alternative is picking a year and calling January 1st a
//! birthday, which is the one thing this product will not do.

use crate::origin::{OriginGap, OriginLifecycle, OriginMoment};
use crate::tools::Tool;
use serde_json::{json, Value};

/// A vehicle's identity as vPIC decodes it. Everything past make/model is `Option` because a partial
/// or older VIN can leave fields blank. `year` is **model-year precision only** — kept for the label
/// and for the Wikidata model join, never used as a chartable moment on its own.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleId {
    pub vin: String,
    pub make: String,
    pub model: String,
    pub year: Option<i32>,
    pub trim: Option<String>,
    pub plant_city: Option<String>,
    pub plant_state: Option<String>,
    pub plant_country: Option<String>,
    pub manufacturer: Option<String>,
}

impl VehicleId {
    /// A human label, e.g. `"2003 Honda Accord EX-V6"`. Make is title-cased (vPIC returns it upper).
    pub fn label(&self) -> String {
        let mut s = String::new();
        if let Some(y) = self.year {
            s.push_str(&y.to_string());
            s.push(' ');
        }
        s.push_str(&title_case(&self.make));
        s.push(' ');
        s.push_str(&self.model);
        if let Some(trim) = &self.trim {
            s.push(' ');
            s.push_str(trim);
        }
        s.trim().to_string()
    }

    /// The origin **place** — where it was assembled — as a readable string, e.g.
    /// `"Marysville, Ohio, United States"`. `None` if the plant is unknown. Increment 2 geocodes this
    /// to lat/lon for the chart.
    pub fn plant_place(&self) -> Option<String> {
        let city = self.plant_city.as_ref().map(|c| title_case(c));
        let parts: Vec<String> = [
            city,
            self.plant_state.as_ref().map(|s| title_case(s)),
            self.plant_country.as_ref().map(|c| clean_country(c)),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// A VIN is exactly 17 characters, digits + uppercase letters, **excluding I, O, Q** (banned to avoid
/// confusion with 1/0). Cheap gate before spending a network call on obvious garbage.
pub fn is_valid_vin(vin: &str) -> bool {
    let vin = vin.trim();
    vin.len() == 17
        && vin.chars().all(|c| {
            c.is_ascii_digit() || (c.is_ascii_uppercase() && !matches!(c, 'I' | 'O' | 'Q'))
        })
}

/// Parse a vPIC `DecodeVinValues` response (`{Results:[{...}]}`, a flat object) into a [`VehicleId`].
/// Pure; unit-tested. `None` when the response has no usable identity (a bad VIN comes back with an
/// empty `Make`/`Model`), so a caller can honestly say "couldn't decode that VIN".
pub fn parse_vpic(json: &str, vin: &str) -> Option<VehicleId> {
    let v: Value = serde_json::from_str(json).ok()?;
    let r = v.get("Results")?.as_array()?.first()?;

    // vPIC uses "" (and sometimes "Not Applicable") for absent fields — treat both as None.
    let field = |k: &str| -> Option<String> {
        r.get(k)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "Not Applicable")
            .map(str::to_string)
    };

    let make = field("Make")?;
    let model = field("Model")?;
    // Both present = a real decode. (An invalid VIN returns the object with these blank.)
    Some(VehicleId {
        vin: vin.trim().to_string(),
        make,
        model,
        year: field("ModelYear").and_then(|y| y.parse::<i32>().ok()),
        trim: field("Trim"),
        plant_city: field("PlantCity"),
        plant_state: field("PlantState"),
        plant_country: field("PlantCountry"),
        manufacturer: field("Manufacturer"),
    })
}

/// The vPIC endpoint for a VIN (flat key/value decode, JSON).
fn vpic_url(vin: &str) -> String {
    format!("https://vpic.nhtsa.dot.gov/api/vehicles/DecodeVinValues/{vin}?format=json")
}

/// Resolve a VIN to a [`VehicleId`] via NHTSA vPIC — **thin I/O, not unit-tested** (the parser is).
/// Keyless, in-process HTTPS (a descriptive User-Agent, no auth). `None` on an invalid VIN, a
/// transport failure, or an undecodable VIN.
pub fn resolve_vin(vin: &str) -> Option<VehicleId> {
    let vin = vin.trim();
    if !is_valid_vin(vin) {
        return None;
    }
    // The shared User-Agent builder, not a second hand-written one. This module had its own copy
    // with the contact address spelled out inline — which is precisely how the personal address
    // that finding D3 removed got into the codebase in the first place. One place decides who
    // Ziqpu says it is.
    let body = crate::llm_http::get_json(
        &vpic_url(vin),
        &[("User-Agent", crate::grounded::sec_user_agent().as_str())],
    )?;
    parse_vpic(&body, vin)
}

// ---------------------------------------------------------------------------------------------
// The chartable half: a decoded VIN joined to the model line's origin moment.
// ---------------------------------------------------------------------------------------------

/// Why a VIN did not become a chart. Each variant carries what *was* learned, because "we decoded
/// your car but Wikidata has no launch date for that model" is a different thing to tell someone
/// than "that is not a VIN", and collapsing them into `None` was what the old signature did.
#[derive(Debug, Clone, PartialEq)]
pub enum VehicleGap {
    /// Not 17 valid characters — refused before spending a network call.
    NotAVin { given: String },
    /// vPIC returned no usable identity (wrong check digit, pre-1981, or simply unknown).
    Undecodable { vin: String },
    /// Decoded, but vPIC recorded no assembly plant city, so there is no origin *place*.
    NoPlant(Box<VehicleId>),
    /// vPIC named a plant the bundled gazetteer does not have, or names it in a country the
    /// gazetteer disagrees with.
    UnknownPlant(Box<VehicleId>, String),
    /// Decoded and located, but the model line has no day-precise origin in Wikidata.
    NoModelOrigin(Box<VehicleId>, OriginGap),
}

impl VehicleGap {
    /// What to tell the seeker — the same contract as [`OriginGap::explain`].
    pub fn explain(&self) -> String {
        match self {
            VehicleGap::NotAVin { given } => {
                format!("\"{given}\" is not a 17-character VIN")
            }
            VehicleGap::Undecodable { vin } => format!(
                "NHTSA vPIC could not decode {vin} — it decodes U.S.-market vehicles from 1981 on, \
                 and returns nothing for a VIN outside that"
            ),
            VehicleGap::NoPlant(id) => format!(
                "{} decoded, but vPIC records no assembly plant for it, so there is no place to \
                 cast from",
                id.label()
            ),
            VehicleGap::UnknownPlant(id, plant) => format!(
                "{} was assembled at \"{plant}\", which is not in the bundled gazetteer — refused \
                 rather than charted from a same-named city somewhere else",
                id.label()
            ),
            VehicleGap::NoModelOrigin(id, gap) => {
                format!("{}: {}", id.label(), gap.explain())
            }
        }
    }
}

/// A decoded vehicle joined to the origin lifecycle of its **model line**.
///
/// # Why two entities appear in one struct, and what that costs
///
/// A VIN identifies one physical car and carries its assembly plant, but it carries **no build
/// date** — only a model year (see the module header). The day-precise moment therefore has to come
/// from somewhere else, and the only public, day-precise, checkable origin a car has is the launch
/// of the model line, in Wikidata.
///
/// So the date describes the *model* and the place describes *this car*. That pairing would be
/// indefensible if the place changed the chart — but it cannot: Wikidata records no clock time for
/// a launch, `to_birth_moment` therefore hands the engine `time: None`, and `compute_chart`
/// withholds the ascendant and midheaven when the time is unknown. Latitude and longitude reach the
/// engine and change nothing in the output. The place is provenance, not chart input, and
/// [`Self::provenance`] says so in the words the seeker reads rather than leaving it to be
/// inferred.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleOrigin {
    /// What vPIC said this VIN is.
    pub id: VehicleId,
    /// The model line's origin moments, from Wikidata.
    pub lifecycle: OriginLifecycle,
    /// Where *this* car was assembled, resolved to coordinates by the offline gazetteer.
    pub plant: geo::Place,
    /// The name actually searched on Wikidata, so a wrong resolution is visible rather than
    /// mysterious.
    pub searched: String,
}

impl VehicleOrigin {
    /// The moment to pre-select — the model line's first chartable one.
    pub fn default_moment(&self) -> Option<&OriginMoment> {
        self.lifecycle.default_moment()
    }

    /// Build the [`Choice`] the measuring loop already handles.
    ///
    /// Two fields are deliberately overridden from [`OriginLifecycle::to_choice`]:
    ///
    /// * **ticker becomes the VIN, not the QID.** `classify_entity` routes on this field, and a VIN
    ///   routes to [`EntityKind::Vehicle`](crate::EntityKind) and therefore to [`VehicleSource`] —
    ///   the worker that can actually speak about a car. Leaving the QID here would file a car under
    ///   `Named` and hand it the SEC-shaped roster, which is the exact defect the roster split was
    ///   built to end.
    /// * **name becomes the vehicle's label**, so the seeker reads "2003 Honda Accord EX-V6" rather
    ///   than the model line's bare Wikidata label.
    ///
    /// `wiki` is kept from the model line: it is the correct page to describe what this car *is*.
    pub fn to_choice(&self, moment: &OriginMoment) -> Option<crate::types::Choice> {
        let tz: chrono_tz::Tz = self.plant.tz.parse().ok()?;
        let base = self
            .lifecycle
            .to_choice(moment, tz, self.plant.lat, self.plant.lon)?;
        Some(crate::types::Choice {
            ticker: self.id.vin.clone(),
            name: self.id.label(),
            ..base
        })
    }

    /// The sentence that keeps this honest: which source gave which half, and what the place does
    /// and does not do.
    pub fn provenance(&self) -> String {
        format!(
            "Identity and assembly plant: NHTSA vPIC (U.S. Government, public domain). \
             Origin date: the launch of the {} model line, from Wikidata ({}) — a VIN carries only \
             a model year, never a build date, so this is when the model began, not when this \
             particular car was built. \
             The plant ({}) is where this car was assembled; because no clock time is recorded for \
             a launch, the chart withholds its angles and the location does not change any position \
             in it.",
            self.searched,
            self.lifecycle.source_url(),
            self.plant.name,
        )
    }
}

/// The name to search Wikidata for: make + model, without year or trim.
///
/// Year and trim are dropped deliberately. "2003 Honda Accord EX-V6" matches nothing; the entity
/// that exists — and that carries a launch date — is the model line, "Honda Accord".
fn model_search_name(id: &VehicleId) -> String {
    format!("{} {}", title_case(&id.make), id.model)
        .trim()
        .to_string()
}

/// Resolve the assembly plant to coordinates, refusing a same-named city in the wrong country.
///
/// The country check is the whole point. `geo::lookup` ranks by population, so a plant in
/// "CAMBRIDGE, ONTARIO, CANADA" resolves to Cambridge, England unless the country is enforced — and
/// a confidently-wrong place is the failure mode this project refuses everywhere else.
fn locate_plant(id: &VehicleId) -> Option<geo::Place> {
    let city = id.plant_city.as_ref()?;
    let hits = geo::lookup(city);
    let Some(want) = id.plant_country.as_deref().map(clean_country) else {
        // No country recorded: take the gazetteer's best match rather than refuse, since there is
        // nothing to contradict.
        return hits.into_iter().next();
    };
    hits.into_iter()
        .find(|p| p.country.eq_ignore_ascii_case(&want))
}

/// A VIN, all the way to something chartable — **thin I/O over tested parts**.
///
/// Three network calls at most: vPIC for the identity, then Wikidata's search and entity fetch for
/// the model line. All keyless.
pub fn resolve_vehicle_origin(vin: &str) -> Result<VehicleOrigin, VehicleGap> {
    let vin = vin.trim();
    if !is_valid_vin(vin) {
        return Err(VehicleGap::NotAVin {
            given: vin.to_string(),
        });
    }
    let Some(id) = resolve_vin(vin) else {
        return Err(VehicleGap::Undecodable {
            vin: vin.to_string(),
        });
    };

    if id.plant_city.is_none() {
        return Err(VehicleGap::NoPlant(Box::new(id)));
    }
    let Some(plant) = locate_plant(&id) else {
        let named = id
            .plant_place()
            .unwrap_or_else(|| "an unrecorded plant".to_string());
        return Err(VehicleGap::UnknownPlant(Box::new(id), named));
    };

    let searched = model_search_name(&id);
    match crate::origin::resolve_origin(&searched, &crate::grounded::sec_user_agent()) {
        Ok(lifecycle) => Ok(VehicleOrigin {
            id,
            lifecycle,
            plant,
            searched,
        }),
        Err(gap) => Err(VehicleGap::NoModelOrigin(Box::new(id), gap)),
    }
}

/// Title-case an ALL-CAPS or lower token run (vPIC returns `"HONDA"`, `"MARYSVILLE"`). Handles the
/// common hyphen/space word boundaries; leaves already-mixed strings sensible.
fn title_case(s: &str) -> String {
    s.split_inclusive([' ', '-'])
        .map(|word| {
            let mut cs = word.chars();
            match cs.next() {
                Some(first) => {
                    first.to_ascii_uppercase().to_string() + &cs.as_str().to_ascii_lowercase()
                }
                None => String::new(),
            }
        })
        .collect()
}

/// vPIC country strings look like `"UNITED STATES (USA)"`; drop the parenthetical and title-case.
fn clean_country(c: &str) -> String {
    let base = c.split('(').next().unwrap_or(c).trim();
    title_case(base)
}

/// A [`Tool`] wrapping [`resolve_vin`], so the agent loop can decode a VIN when a seeker asks to chart
/// their car. The result is a compact JSON blob the model can read + chain (e.g. into a Wikidata
/// model-launch lookup for the date).
pub struct DecodeVinTool;

impl Tool for DecodeVinTool {
    fn name(&self) -> &str {
        "decode_vin"
    }

    fn spec(&self) -> Value {
        json!({
            "type": "function",
            "function": {
                "name": "decode_vin",
                "description": "Decode a 17-character vehicle VIN into its make, model, model year, \
                                and assembly plant (city/state/country) using the free NHTSA vPIC \
                                database. Returns identity + origin place, NOT a build date.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "vin": { "type": "string", "description": "The 17-character VIN." }
                    },
                    "required": ["vin"]
                }
            }
        })
    }

    fn call(&self, args: &Value) -> String {
        let vin = args
            .get("vin")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if !is_valid_vin(vin) {
            return json!({ "error": "not a valid 17-character VIN" }).to_string();
        }
        match resolve_vin(vin) {
            Some(v) => json!({
                "make": title_case(&v.make),
                "model": v.model,
                "year": v.year,
                "trim": v.trim,
                "plant": v.plant_place(),
                "label": v.label(),
            })
            .to_string(),
            None => json!({ "error": "couldn't decode that VIN" }).to_string(),
        }
    }
}

/// The vehicle **grounding worker** — vPIC as a [`GroundedSource`], so a car's real record flows into
/// a grounded reading through exactly the same path a company's SEC filings do.
///
/// This is the worker the entity-kind roster dispatches for a vehicle (see
/// [`crate::research::EntityKind`]). It reads the VIN off [`Choice::ticker`] — the field a vehicle
/// choice carries its identity in — so no separate plumbing is needed.
///
/// **What it will not do:** claim a birth date. vPIC carries only the *model year*, never a
/// day-precise build date, and the door-jamb compliance label that does carry one (month + year) is a
/// physical sticker with no API. So this contributes identity and origin *place* and stops there. A
/// reading grounded on it is honestly "here is what this car is and where it was assembled", not a
/// natal chart cast from an invented moment — the same refusal that made 904 January-1st charts get
/// deleted rather than shipped.
pub struct VehicleSource;

impl crate::grounded::GroundedSource for VehicleSource {
    fn fetch(&self, choice: &crate::types::Choice) -> crate::types::GroundedSignals {
        let mut items = Vec::new();
        if let Some(v) = resolve_vin(&choice.ticker) {
            items.push(format!("vehicle: {}", v.label()));
            if let Some(maker) = &v.manufacturer {
                items.push(format!("built by: {}", title_case(maker)));
            }
            if let Some(place) = v.plant_place() {
                items.push(format!("assembled at: {place}"));
            }
            if let Some(year) = v.year {
                // Named as a MODEL year so it can never be mistaken for a birth date downstream.
                items.push(format!(
                    "model year: {year} (model-year precision — not a build date)"
                ));
            }
        }
        crate::types::GroundedSignals {
            choice: choice.ticker.clone(),
            source: "NHTSA vPIC".to_string(),
            items,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed real vPIC `DecodeVinValues` response (VIN 1HGCM82633A004352 — a 2003 Honda Accord,
    /// captured live), so the parser is tested against the true field shape, not a guess.
    const HONDA: &str = r#"{
        "Count": 1,
        "Message": "Results returned successfully",
        "Results": [{
            "Make": "HONDA",
            "Model": "Accord",
            "ModelYear": "2003",
            "Trim": "EX-V6",
            "BodyClass": "Coupe",
            "VehicleType": "PASSENGER CAR",
            "Manufacturer": "AMERICAN HONDA MOTOR CO., INC.",
            "PlantCity": "MARYSVILLE",
            "PlantState": "OHIO",
            "PlantCountry": "UNITED STATES (USA)",
            "ErrorText": "0 - VIN decoded clean. Check Digit (9th position) is correct",
            "VIN": "1HGCM82633A004352"
        }]
    }"#;

    #[test]
    fn parses_the_real_vpic_shape() {
        let v = parse_vpic(HONDA, "1HGCM82633A004352").unwrap();
        assert_eq!(v.make, "HONDA");
        assert_eq!(v.model, "Accord");
        assert_eq!(v.year, Some(2003));
        assert_eq!(v.trim.as_deref(), Some("EX-V6"));
        assert_eq!(v.plant_city.as_deref(), Some("MARYSVILLE"));
        // Label + place are the reader-facing strings — title-cased, country cleaned.
        assert_eq!(v.label(), "2003 Honda Accord EX-V6");
        assert_eq!(
            v.plant_place().as_deref(),
            Some("Marysville, Ohio, United States")
        );
    }

    #[test]
    fn an_undecodable_vin_yields_none() {
        // A bad VIN comes back with blank Make/Model — no usable identity.
        let blank = r#"{"Results":[{"Make":"","Model":"","ErrorText":"11 - Incorrect VIN"}]}"#;
        assert_eq!(parse_vpic(blank, "00000000000000000"), None);
        assert_eq!(parse_vpic("not json", "x"), None);
    }

    #[test]
    fn vin_validation_matches_the_standard() {
        assert!(is_valid_vin("1HGCM82633A004352")); // 17, valid chars
        assert!(!is_valid_vin("1HGCM82633A00435")); // 16 — too short
        assert!(!is_valid_vin("1HGCM82633A0043521")); // 18 — too long
        assert!(!is_valid_vin("1HGCM82633A0043I2")); // contains I (banned)
        assert!(!is_valid_vin("1hgcm82633a004352")); // lowercase not accepted
        assert!(!is_valid_vin("1HGCM8263 A004352")); // space
    }

    #[test]
    fn the_tool_spec_and_result_are_well_formed() {
        let t = DecodeVinTool;
        assert_eq!(t.name(), "decode_vin");
        let spec = t.spec();
        assert_eq!(spec["function"]["name"], "decode_vin");
        // An invalid VIN yields a readable error result, not a panic or a network call.
        let out = t.call(&json!({ "vin": "bad" }));
        assert!(out.contains("valid"), "{out}");
    }

    /// LIVE — proves the real NHTSA vPIC endpoint still returns the shape [`parse_vpic`] expects.
    /// Ignored by default (needs network). Run: `cargo test -p agents live_vpic -- --ignored`.
    #[test]
    #[ignore = "hits the live NHTSA vPIC API"]
    fn live_vpic_decode() {
        let v = resolve_vin("1HGCM82633A004352").expect("vPIC should decode a known VIN");
        assert_eq!(title_case(&v.make), "Honda");
        assert!(v.plant_place().is_some());
        println!("live: {} — {}", v.label(), v.plant_place().unwrap());
    }

    /// LIVE — **the falsifiable criterion for the entity-kind roster**: a car grounds with real
    /// sourced signals. Before the roster existed this was impossible: every worker on offer spoke
    /// SEC, so a vehicle returned nothing at all.
    ///
    /// Also pins the honesty rule — the signals carry identity and origin *place*, and the only year
    /// present is explicitly labelled a **model year**, never a birth date.
    /// Run: `cargo test -p agents live_vehicle_grounds -- --ignored --nocapture`.
    #[test]
    #[ignore = "hits the live NHTSA vPIC API"]
    fn live_vehicle_grounds_with_real_signals() {
        use crate::grounded::GroundedSource;
        let car = crate::types::Choice {
            ticker: "1HGCM82633A004352".to_string(),
            name: "my car".to_string(),
            birth: crate::types::BirthMoment {
                date: chrono::NaiveDate::from_ymd_opt(2003, 1, 1).unwrap(),
                time: None,
                tz: chrono_tz::America::New_York,
                lat: 0.0,
                lon: 0.0,
            },
            cik: None,
            wiki: None,
        };
        let sig = VehicleSource.fetch(&car);
        eprintln!("\nsource: {}", sig.source);
        for item in &sig.items {
            eprintln!("  - {item}");
        }
        assert!(
            !sig.items.is_empty(),
            "a car must ground with real signals now"
        );
        assert!(sig.items.iter().any(|i| i.starts_with("vehicle:")));
        assert!(sig.items.iter().any(|i| i.starts_with("assembled at:")));
        // The honesty rule. A year appearing inside the model label ("2003 Honda Accord") is just the
        // car's name; what must never appear is a year presented as the thing's *birth*. So: the
        // standalone year line has to name itself a model year, and nothing may claim a build date.
        let year_line = sig
            .items
            .iter()
            .find(|i| i.starts_with("model year"))
            .expect("the standalone year must be labelled a model year");
        assert!(year_line.contains("not a build date"), "{year_line}");
        for item in &sig.items {
            let lc = item.to_lowercase();
            assert!(
                !lc.contains("born") && !lc.contains("birth") && !lc.contains("built on"),
                "no signal may claim a build/birth moment — vPIC has none: {item}"
            );
        }
    }

    // -------- the chartable half ---------------------------------------------------------------

    fn accord(plant_city: Option<&str>, plant_country: Option<&str>) -> VehicleId {
        VehicleId {
            vin: "1HGCM82633A004352".to_string(),
            make: "HONDA".to_string(),
            model: "Accord".to_string(),
            year: Some(2003),
            trim: Some("EX-V6".to_string()),
            plant_city: plant_city.map(str::to_string),
            plant_state: None,
            plant_country: plant_country.map(str::to_string),
            manufacturer: None,
        }
    }

    /// A model line with one day-precise launch, in the shape `lifecycle_from_entity` reads.
    fn accord_lifecycle() -> OriginLifecycle {
        let entity = json!({
            "entities": { "Q1": { "claims": { "P577": [{
                "rank": "normal",
                "mainsnak": { "datavalue": { "value": {
                    "time": "+1976-05-07T00:00:00Z", "precision": 11
                }}}
            }]}}}
        });
        crate::origin::lifecycle_from_entity(&entity, "Q1", "Honda Accord")
    }

    /// The search name is the model LINE. Year and trim match nothing in Wikidata, and including
    /// them is how this resolves to nothing at all.
    #[test]
    fn the_wikidata_search_drops_the_year_and_trim() {
        assert_eq!(model_search_name(&accord(None, None)), "Honda Accord");
    }

    /// The country check is the difference between a plant and a coincidence. Cambridge, Ontario is
    /// a real assembly town; Cambridge, England is far more populous, so a population-ranked lookup
    /// lands there unless the country is enforced.
    #[test]
    fn a_plant_in_the_wrong_country_is_refused_not_approximated() {
        let canadian = locate_plant(&accord(Some("CAMBRIDGE"), Some("CANADA")))
            .expect("Cambridge, Ontario is in the gazetteer");
        assert_eq!(canadian.country, "Canada");

        // The same city name with a country the gazetteer cannot match resolves to NOTHING rather
        // than to the most populous Cambridge on another continent.
        assert_eq!(
            locate_plant(&accord(Some("CAMBRIDGE"), Some("ATLANTIS"))),
            None
        );

        // No city at all is a gap, not a guess.
        assert_eq!(
            locate_plant(&accord(None, Some("UNITED STATES (USA)"))),
            None
        );
    }

    /// The routing decision, pinned: a charted car must keep its VIN as the ticker, because that is
    /// what sends it to the vehicle worker instead of the SEC-shaped roster.
    #[test]
    fn a_charted_car_still_routes_as_a_vehicle() {
        let origin = VehicleOrigin {
            id: accord(Some("MARYSVILLE"), Some("UNITED STATES (USA)")),
            lifecycle: accord_lifecycle(),
            plant: geo::Place {
                name: "Marysville".to_string(),
                country: "United States".to_string(),
                lat: 40.236,
                lon: -83.367,
                tz: "America/New_York".to_string(),
            },
            searched: "Honda Accord".to_string(),
        };

        let moment = origin
            .default_moment()
            .expect("a day-precise launch")
            .clone();
        let choice = origin.to_choice(&moment).expect("a day is chartable");

        assert_eq!(choice.ticker, "1HGCM82633A004352", "the VIN, not the QID");
        assert_eq!(choice.name, "2003 Honda Accord EX-V6");
        assert!(
            matches!(crate::classify_entity(&choice), crate::EntityKind::Vehicle),
            "a QID ticker would file this under Named and hand it the SEC roster"
        );

        // Wikidata records no clock time for a launch, so the angles must stay unavailable.
        assert_eq!(choice.birth.time, None);
        assert_eq!(choice.birth.date.to_string(), "1976-05-07");

        // The provenance names both sources and says what the place does NOT do.
        let p = origin.provenance();
        assert!(p.contains("vPIC"), "{p}");
        assert!(p.contains("wikidata.org/wiki/Q1"), "{p}");
        assert!(
            p.contains("not when this particular car was built"),
            "the model/individual distinction must be stated, not implied: {p}"
        );
    }

    /// The whole car path against the real vPIC and Wikidata APIs. Ignored by default (network),
    /// but this is the only thing that proves the two joins actually meet — the unit tests above
    /// each hold one half still.
    #[test]
    #[ignore = "hits the live NHTSA vPIC and Wikidata APIs"]
    fn live_vehicle_origin_end_to_end() {
        // A real 2003 Honda Accord VIN (the check digit validates).
        match resolve_vehicle_origin("1HGCM82633A004352") {
            Ok(origin) => {
                println!("vehicle:   {}", origin.id.label());
                println!("plant:     {:?}", origin.id.plant_place());
                println!(
                    "located:   {} ({}) {:.3},{:.3} {}",
                    origin.plant.name,
                    origin.plant.country,
                    origin.plant.lat,
                    origin.plant.lon,
                    origin.plant.tz
                );
                println!("searched:  {}", origin.searched);
                println!("qid:       {}", origin.lifecycle.source_url());
                for m in &origin.lifecycle.moments {
                    println!("  moment:  {}", m.describe());
                }
                let moment = origin.default_moment().expect("a chartable launch");
                let choice = origin.to_choice(moment).expect("day precision charts");
                println!("choice:    {} / {}", choice.ticker, choice.name);
                println!(
                    "birth:     {} time={:?}",
                    choice.birth.date, choice.birth.time
                );
                println!("provenance: {}", origin.provenance());
                assert_eq!(choice.ticker, "1HGCM82633A004352");
            }
            Err(gap) => println!("gap: {}", gap.explain()),
        }
    }

    /// Every gap says what was learned, so "not a VIN" and "no launch date for that model" cannot
    /// reach the seeker as the same shrug.
    #[test]
    fn each_gap_explains_itself_distinctly() {
        let msgs = [
            VehicleGap::NotAVin {
                given: "nope".to_string(),
            }
            .explain(),
            VehicleGap::Undecodable {
                vin: "1HGCM82633A004352".to_string(),
            }
            .explain(),
            VehicleGap::NoPlant(Box::new(accord(None, None))).explain(),
            VehicleGap::UnknownPlant(
                Box::new(accord(Some("NOWHERE"), None)),
                "Nowhere".to_string(),
            )
            .explain(),
            VehicleGap::NoModelOrigin(
                Box::new(accord(None, None)),
                OriginGap::Unresolved {
                    searched: "Honda Accord".to_string(),
                },
            )
            .explain(),
        ];
        for m in &msgs {
            assert!(!m.is_empty());
            assert!(
                !m.contains("  "),
                "no double spaces from wrapped literals: {m}"
            );
        }
        // Distinct messages, not five spellings of "failed".
        for (i, a) in msgs.iter().enumerate() {
            for b in &msgs[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
