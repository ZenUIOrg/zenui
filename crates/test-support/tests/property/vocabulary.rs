//! 类型化词汇：canonical 名称、旧名、区分大小写与未知名称错误。
//!
//! 登记表是唯一名称来源；本套件从登记表反向生成名称，再经公开查找入口
//! 往返，验证 canonical 反查、别名指向同一值、名称唯一与未知名称不回退。

use zenui_style::vocabulary::{
    ATTR_KEYS, AttrKey, COLLISION_POLICIES, CollisionPolicy, EVENT_KEYS, EventKey, INTRINSICS,
    Intrinsic, PLACEMENT_ALIGNS, PLACEMENT_SIDES, PlacementAlign, PlacementSide, ROLES, Role,
    UnknownName, VocabularyKind,
};
use zenui_test_support::fuzz::{Rng, corpus_lines, text_candidates};

use crate::support::{cases_from_env, caught, check, check_case, seed_from_env};

const SUITE: &str = "vocabulary";
const SEED: u64 = 0x0C1A_55F0_0000_0002;
const DEFAULT_CASES: usize = 512;

const CORPUS: &str = include_str!("corpus/vocabulary.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Domain {
    Intrinsic,
    Role,
    Attr,
    Event,
    Side,
    Align,
    Collision,
}

impl Domain {
    fn parse(text: &str) -> Result<Self, String> {
        Ok(match text {
            "intrinsic" => Self::Intrinsic,
            "role" => Self::Role,
            "attr" => Self::Attr,
            "event" => Self::Event,
            "side" => Self::Side,
            "align" => Self::Align,
            "collision" => Self::Collision,
            other => return Err(format!("unknown vocabulary domain {other:?}")),
        })
    }

    fn kind(self) -> VocabularyKind {
        match self {
            Self::Intrinsic => VocabularyKind::Intrinsic,
            Self::Role => VocabularyKind::Role,
            Self::Attr => VocabularyKind::Attribute,
            Self::Event => VocabularyKind::Event,
            Self::Side => VocabularyKind::PlacementSide,
            Self::Align => VocabularyKind::PlacementAlign,
            Self::Collision => VocabularyKind::CollisionPolicy,
        }
    }

    /// 语料行使用的稳定域名。
    fn token(self) -> &'static str {
        match self {
            Self::Intrinsic => "intrinsic",
            Self::Role => "role",
            Self::Attr => "attr",
            Self::Event => "event",
            Self::Side => "side",
            Self::Align => "align",
            Self::Collision => "collision",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    Intrinsic(Intrinsic),
    Role(Role),
    Attr(AttrKey),
    Event(EventKey),
    Side(PlacementSide),
    Align(PlacementAlign),
    Collision(CollisionPolicy),
}

impl Value {
    fn name(self) -> &'static str {
        match self {
            Self::Intrinsic(value) => value.name(),
            Self::Role(value) => value.name(),
            Self::Attr(value) => value.name(),
            Self::Event(value) => value.name(),
            Self::Side(value) => value.name(),
            Self::Align(value) => value.name(),
            Self::Collision(value) => value.name(),
        }
    }

    fn domain(self) -> Domain {
        match self {
            Self::Intrinsic(_) => Domain::Intrinsic,
            Self::Role(_) => Domain::Role,
            Self::Attr(_) => Domain::Attr,
            Self::Event(_) => Domain::Event,
            Self::Side(_) => Domain::Side,
            Self::Align(_) => Domain::Align,
            Self::Collision(_) => Domain::Collision,
        }
    }
}

fn lookup(domain: Domain, name: &str) -> Result<Value, UnknownName> {
    match domain {
        Domain::Intrinsic => Intrinsic::from_name(name).map(Value::Intrinsic),
        Domain::Role => Role::from_name(name).map(Value::Role),
        Domain::Attr => AttrKey::from_name(name).map(Value::Attr),
        Domain::Event => EventKey::from_name(name).map(Value::Event),
        Domain::Side => PlacementSide::from_name(name).map(Value::Side),
        Domain::Align => PlacementAlign::from_name(name).map(Value::Align),
        Domain::Collision => CollisionPolicy::from_name(name).map(Value::Collision),
    }
}

/// 一条登记记录；别名与 canonical 名称共用同一个值。
struct Entry {
    value: Value,
    name: &'static str,
    aliases: &'static [&'static str],
}

fn entries() -> Vec<Entry> {
    let mut entries = Vec::new();
    for entry in INTRINSICS {
        entries.push(Entry {
            value: Value::Intrinsic(entry.intrinsic()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    for entry in ROLES {
        entries.push(Entry {
            value: Value::Role(entry.value()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    for entry in ATTR_KEYS {
        entries.push(Entry {
            value: Value::Attr(entry.value()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    for entry in EVENT_KEYS {
        entries.push(Entry {
            value: Value::Event(entry.value()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    for entry in PLACEMENT_SIDES {
        entries.push(Entry {
            value: Value::Side(entry.value()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    for entry in PLACEMENT_ALIGNS {
        entries.push(Entry {
            value: Value::Align(entry.value()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    for entry in COLLISION_POLICIES {
        entries.push(Entry {
            value: Value::Collision(entry.value()),
            name: entry.name(),
            aliases: entry.aliases(),
        });
    }
    entries
}

fn verify_name(domain: Domain, name: &str) -> Result<Option<Value>, String> {
    match caught(|| lookup(domain, name))? {
        Ok(value) => {
            if value.domain() != domain {
                return Err(format!(
                    "lookup in {domain:?} returned a {:?} value",
                    value.domain()
                ));
            }
            let canonical = value.name();
            match caught(|| lookup(domain, canonical))? {
                Ok(round_trip) => {
                    if round_trip != value {
                        return Err(format!(
                            "canonical name {canonical:?} round-trips to {round_trip:?} instead of {value:?}"
                        ));
                    }
                }
                Err(error) => {
                    return Err(format!(
                        "canonical name {canonical:?} no longer parses: {error}"
                    ));
                }
            }
            Ok(Some(value))
        }
        Err(error) => {
            if error.kind() != domain.kind() {
                return Err(format!(
                    "unknown name {name:?} reports kind {:?}, expected {:?}",
                    error.kind(),
                    domain.kind()
                ));
            }
            if error.name() != name {
                return Err(format!(
                    "unknown name error reports {:?} instead of {name:?}",
                    error.name()
                ));
            }
            Ok(None)
        }
    }
}

fn generated(rng: &mut Rng, entries: &[Entry]) -> (Domain, String) {
    let domains = [
        Domain::Intrinsic,
        Domain::Role,
        Domain::Attr,
        Domain::Event,
        Domain::Side,
        Domain::Align,
        Domain::Collision,
    ];
    let domain = *rng.pick(&domains);
    if rng.below(4) == 0 {
        let entry = &entries[rng.below(entries.len() as u32) as usize];
        let mut name = if !entry.aliases.is_empty() && rng.boolean() {
            entry.aliases[rng.below(entry.aliases.len() as u32) as usize].to_owned()
        } else {
            entry.name.to_owned()
        };
        match rng.below(4) {
            0 => name.push('x'),
            1 => name = name.to_uppercase(),
            2 => name.insert(0, ' '),
            _ => {}
        }
        return (entry.value.domain(), name);
    }
    let alphabet = ['a', 'B', 'z', '0', '9', '-', '_', ':', ' ', 'é', '中', '🦀'];
    let length = rng.below(13) as usize;
    let mut name = String::new();
    for _ in 0..length {
        name.push(*rng.pick(&alphabet));
    }
    (domain, name)
}

#[test]
fn every_registry_entry_round_trips_and_names_stay_unique() {
    let seed = seed_from_env(SEED);
    let entries = entries();
    assert!(!entries.is_empty());
    for domain in [
        Domain::Intrinsic,
        Domain::Role,
        Domain::Attr,
        Domain::Event,
        Domain::Side,
        Domain::Align,
        Domain::Collision,
    ] {
        let mut names = Vec::new();
        for entry in entries
            .iter()
            .filter(|entry| entry.value.domain() == domain)
        {
            let case = format!("{:?}|{}", domain, entry.name);
            check(
                SUITE,
                seed,
                &case,
                verify_name(domain, entry.name).map(|_| ()),
            );
            for alias in entry.aliases {
                let case = format!("{:?}|{alias}", domain);
                check(SUITE, seed, &case, verify_name(domain, alias).map(|_| ()));
                if names.contains(alias) {
                    check(
                        SUITE,
                        seed,
                        &case,
                        Err(format!("alias {alias:?} is registered twice")),
                    );
                }
                names.push(*alias);
            }
            if names.contains(&entry.name) {
                check(
                    SUITE,
                    seed,
                    &case,
                    Err(format!("name {:?} is registered twice", entry.name)),
                );
            }
            names.push(entry.name);
            let uppercase = entry.name.to_uppercase();
            if caught(|| lookup(domain, &uppercase))
                .map(|result| result.is_ok())
                .unwrap_or(true)
            {
                check(
                    SUITE,
                    seed,
                    &case,
                    Err(format!(
                        "canonical name {:?} is case-insensitive (accepted {uppercase:?})",
                        entry.name
                    )),
                );
            }
        }
    }
}

#[test]
fn documented_legacy_aliases_resolve_to_the_canonical_value() {
    let seed = seed_from_env(SEED);
    for (name, expected) in [
        ("aria:label", AttrKey::Label),
        ("aria:pressed", AttrKey::Pressed),
    ] {
        let case = format!("attr|{name}");
        let result = match caught(|| AttrKey::from_name(name)) {
            Ok(Ok(value)) if value == expected => Ok(()),
            Ok(Ok(value)) => Err(format!("{name:?} resolved to {value:?}")),
            Ok(Err(error)) => Err(format!("{name:?} is no longer accepted: {error}")),
            Err(detail) => Err(detail),
        };
        check(SUITE, seed, &case, result);
    }
}

#[test]
fn the_corpus_exercises_valid_aliases_and_unknown_names() {
    let seed = seed_from_env(SEED);
    let mut accepted = 0;
    let mut rejected = 0;
    for line in corpus_lines(CORPUS) {
        let case = format!("line {}: {}", line.line(), line.text());
        let result = (|| {
            let (domain, name) = line
                .text()
                .split_once('|')
                .ok_or_else(|| format!("corpus line {:?} lacks `domain|name`", line.text()))?;
            let domain = Domain::parse(domain)?;
            let outcome = verify_name(domain, name)?;
            if outcome.is_some() {
                accepted += 1;
            } else {
                rejected += 1;
            }
            Ok(())
        })();
        check(SUITE, seed, &case, result);
    }
    assert!(accepted > 0, "the corpus must contain accepted names");
    assert!(rejected > 0, "the corpus must contain rejected names");
}

#[test]
fn generated_names_never_panic_and_keep_the_domain_error() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES);
    let entries = entries();
    let mut rng = Rng::new(seed);
    for index in 0..cases {
        let (domain, name) = generated(&mut rng, &entries);
        let label = format!("case {index}: {domain:?}|{name}");
        check_case(
            SUITE,
            seed,
            &label,
            (domain, name),
            |(_, name)| name.chars().count(),
            |(domain, name)| {
                text_candidates(name)
                    .into_iter()
                    .map(|candidate| (*domain, candidate))
                    .collect()
            },
            |(domain, name)| format!("{}|{name}", domain.token()),
            |(domain, name)| verify_name(*domain, name).map(|_| ()),
        );
    }
}

#[test]
fn generated_names_are_reproducible_from_the_seed() {
    let seed = seed_from_env(SEED);
    let cases = cases_from_env(DEFAULT_CASES);
    let entries = entries();
    let mut first = Rng::new(seed);
    let mut second = Rng::new(seed);
    for index in 0..cases {
        let left = generated(&mut first, &entries);
        let right = generated(&mut second, &entries);
        assert_eq!(left, right, "case {index} diverged for seed {seed:#x}");
    }
}
