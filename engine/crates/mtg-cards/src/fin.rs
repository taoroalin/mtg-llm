//! Magic: The Gathering — FINAL FANTASY (set code `FIN`).
//!
//! # Status: data imported, behaviors landing incrementally
//!
//! The full 307-card set imports from `data/fin.cards` (a converted Scryfall
//! dump; see `scripts/scryfall_to_cards.py`). Coverage comes in three tiers,
//! and the numbers are reported honestly by `SetCoverage` rather than assumed:
//!
//! - **Data-only.** The Town dual-land cycle ("This land enters tapped." +
//!   "{T}: Add {X} or {Y}."), mana creatures, and keyword-only cards verify at
//!   import with no code.
//! - **Behaviors below.** Hand-confirmed implementations, each marked
//!   `verified` here only after its test pins the oracle text.
//! - **Everything else** imports unverified, and `build_deck` refuses to play
//!   it. FIN is a dense set — sagas, transforms, melds, equipment — and a card
//!   that is not implemented must stay visibly unimplemented rather than
//!   silently wrong.
//!
//! # Adding a card
//!
//! Write a `NamedBehavior` entry (scripted tier if the [`Effect`] vocabulary
//! covers the text exactly, hand-written tier otherwise), add a test that pins
//! the behavior to the oracle text, and add the name to the entry. `load`
//! attaches it and marks the card verified; the debug assertion catches a
//! renamed or missing card.
//!
//! # Regenerating the data
//!
//! `data/fin.cards` is tracked in the repo. To rebuild it (new printing,
//! oracle errata), extract the set from a Scryfall dump and convert:
//!
//! ```text
//! curl 'https://api.scryfall.com/cards/search?q=set:fin&format=json' > data/fin_scryfall.json
//! python3 scripts/scryfall_to_cards.py data/fin_scryfall.json > data/fin.cards
//! ```
//!
//! (The repo root's `scryfall.py download` bulk data also contains the set;
//! either source produces the same cards.)

use mtg_core::card::{BehaviorId, CardDb, Keywords, TypeSet};
use mtg_core::effect::{
    apply_effect, AbilitySpec, BehaviorRegistry, CardBehavior, Effect, Pick, Resolution,
    ResolveCtx, Scope, ScriptedCard, SpellScript, SpendPurpose, Target, TargetKind,
    TargetRequirement, TriggerKind, WardCost,
};
use mtg_core::ids::{ObjId, PlayerId, ZoneKind};
use mtg_core::mana::Color;
use mtg_core::state::Game;
use std::sync::Arc;

/// Load the FIN set.
///
/// `card_data` is the contents of `data/fin.cards`. Without it the set is
/// empty — the module never fabricates card data.
pub fn load(card_data: Option<&str>) -> crate::CardSet {
    let mut db = CardDb::new();
    let mut registry = BehaviorRegistry::new();

    let ids: Vec<BehaviorId> = BEHAVIORS.iter().map(|b| registry.register((b.make)())).collect();

    if let Some(text) = card_data {
        let report = crate::import::import(text, &mut db);
        debug_assert!(
            report.errors.is_empty(),
            "FIN import errors: {:?}",
            report.errors
        );

        // The main set has no basic lands (FIN prints them in adjacent
        // products), but every deck needs them.
        // Each basic carries its land subtype: landcycling ("search for a
        // Mountain card") searches by subtype, not by name (CR 205.3i).
        for (name, color) in [
            ("Plains", Color::White),
            ("Island", Color::Blue),
            ("Swamp", Color::Black),
            ("Mountain", Color::Red),
            ("Forest", Color::Green),
        ] {
            let subtype = db.intern_subtype(name);
            let mut land = mtg_core::card::CardData::basic_land(name, color);
            land.subtypes = vec![subtype];
            db.add(land);
        }

        // Token cards referenced by behaviors. Tokens live in the same card
        // table as everything else; `Effect::CreateToken` finds them by name.
        let hero_subtype = db.intern_subtype("Hero");
        let mut hero = mtg_core::card::CardData::creature("Hero", "", 1, 1);
        hero.subtypes = vec![hero_subtype];
        hero.verified = true;
        db.add(hero);

        let dog_subtype = db.intern_subtype("Dog");
        let mut darkstar = mtg_core::card::CardData::creature("Darkstar", "", 2, 2);
        darkstar.supertypes = mtg_core::card::SuperTypes::LEGENDARY;
        darkstar.colors = mtg_core::mana::ColorSet::of(Color::White)
            .union(mtg_core::mana::ColorSet::of(Color::Black));
        darkstar.subtypes = vec![dog_subtype];
        darkstar.verified = true;
        db.add(darkstar);

        let wizard_subtype = db.intern_subtype("Wizard");
        let mut wizard = mtg_core::card::CardData::creature("Wizard", "", 0, 1);
        wizard.colors = mtg_core::mana::ColorSet::of(Color::Black);
        wizard.subtypes = vec![wizard_subtype];
        wizard.verified = true;
        db.add(wizard);

        // Treasure: "{T}, Sacrifice this token: Add one mana of any color."
        // Modeled as an any-color mana source consumed by tapping, which keeps
        // it usable inside cost payment where it actually matters.
        let treasure_subtype = db.intern_subtype("Treasure");
        let mut treasure =
            mtg_core::card::CardData::new("Treasure", "", mtg_core::card::TypeSet::ARTIFACT);
        treasure.subtypes = vec![treasure_subtype];
        treasure.produces = mtg_core::mana::ColorSet::ALL;
        treasure.produces_amount = 1;
        treasure.sacrifice_on_tap = true;
        treasure.verified = true;
        db.add(treasure);

        // No printed FIN card carries the Ninja subtype — it only exists as
        // Ninja's Blades' grant — so intern it here or the grant resolves to
        // nothing. Demon likewise backs Ardyn's copy exception.
        db.intern_subtype("Ninja");
        db.intern_subtype("Demon");

        // Frog: Quina's 1/1 green bonus token.
        let frog_subtype = db.intern_subtype("Frog");
        let mut frog = mtg_core::card::CardData::creature("Frog", "", 1, 1);
        frog.colors = mtg_core::mana::ColorSet::of(Color::Green);
        frog.subtypes = vec![frog_subtype];
        frog.verified = true;
        db.add(frog);

        // Elemental: the Wandering Minstrel's 2/2 all-colors token.
        let elemental_subtype = db.intern_subtype("Elemental");
        let mut elemental = mtg_core::card::CardData::creature("Elemental", "", 2, 2);
        elemental.colors = mtg_core::mana::ColorSet::ALL;
        elemental.subtypes = vec![elemental_subtype];
        elemental.verified = true;
        db.add(elemental);

        // Angelo: Rinoa's legendary 1/1 green-white Dog token.
        let mut angelo = mtg_core::card::CardData::creature("Angelo", "", 1, 1);
        angelo.supertypes = mtg_core::card::SuperTypes::LEGENDARY;
        angelo.colors = mtg_core::mana::ColorSet::of(Color::Green)
            .union(mtg_core::mana::ColorSet::of(Color::White));
        angelo.subtypes = vec![dog_subtype];
        angelo.verified = true;
        db.add(angelo);

        // Food: "{2}, {T}, Sacrifice this token: You gain 3 life." The
        // ability is a real activation (behavior attached below by name).
        let food_subtype = db.intern_subtype("Food");
        let mut food =
            mtg_core::card::CardData::new("Food", "", mtg_core::card::TypeSet::ARTIFACT);
        food.subtypes = vec![food_subtype];
        food.verified = true;
        db.add(food);

        let knight_subtype = db.intern_subtype("Knight");
        let mut knight = mtg_core::card::CardData::creature("Knight", "", 2, 2);
        knight.colors = mtg_core::mana::ColorSet::of(Color::White);
        knight.subtypes = vec![knight_subtype];
        knight.verified = true;
        db.add(knight);

        // "2/2 green Bird ... 'Whenever a land you control enters, this token
        // gets +1/+0 until end of turn.'" — shared by Fat Chocobo, Choco-Comet
        // and Gysahl Greens.
        let bird_subtype = db.intern_subtype("Bird");
        let mut bird = mtg_core::card::CardData::creature("Bird", "", 2, 2);
        bird.colors = mtg_core::mana::ColorSet::of(Color::Green);
        bird.subtypes = vec![bird_subtype];
        bird.verified = true;
        db.add(bird);

        let moogle_subtype = db.intern_subtype("Moogle");
        let mut moogle = mtg_core::card::CardData::creature("Moogle", "", 1, 2)
            .with_keywords(Keywords::LIFELINK);
        moogle.colors = mtg_core::mana::ColorSet::of(Color::White);
        moogle.subtypes = vec![moogle_subtype];
        moogle.verified = true;
        db.add(moogle);

        // "3/3 blue Robot Warrior artifact creature token" (Retrieve the
        // Esper).
        let robot_subtypes = vec![db.intern_subtype("Robot"), db.intern_subtype("Warrior")];
        let mut robot = mtg_core::card::CardData::creature("Robot", "", 3, 3);
        robot.types = TypeSet::CREATURE.union(TypeSet::ARTIFACT);
        robot.colors = mtg_core::mana::ColorSet::of(Color::Blue);
        robot.subtypes = robot_subtypes;
        robot.verified = true;
        db.add(robot);

        // "2/2 black Horror creature token" (The Final Days).
        let horror_subtype = db.intern_subtype("Horror");
        let mut horror = mtg_core::card::CardData::creature("Horror", "", 2, 2);
        horror.colors = mtg_core::mana::ColorSet::of(Color::Black);
        horror.subtypes = vec![horror_subtype];
        horror.verified = true;
        db.add(horror);

        attach_behaviors(&mut db, &ids);
    }

    crate::CardSet {
        code: "FIN",
        name: "Magic: The Gathering — FINAL FANTASY",
        db: Arc::new(db),
        behaviors: Arc::new(registry),
    }
}

/// Load from the conventional on-disk location, if the data has been fetched.
pub fn load_from_disk() -> Option<crate::CardSet> {
    // Relative to the workspace root, where the CLI runs; also try one level
    // up so `cargo test -p mtg-cards` finds it.
    for path in ["data/fin.cards", "../data/fin.cards", "../../data/fin.cards"] {
        if let Ok(text) = std::fs::read_to_string(path) {
            return Some(load(Some(&text)));
        }
    }
    None
}

/// Whether the set has usable card data loaded.
pub fn is_populated(set: &crate::CardSet) -> bool {
    !set.db.is_empty()
}

// ------------------------------------------------------------------- decks

/// Decks buildable entirely from verified FIN cards.
///
/// Small on purpose: a deck slot is earned by implementing cards, and the
/// `verified` gate in `build_deck` enforces it. As coverage grows these get
/// closer to real FIN limited decks.
pub const HEROES_GW: crate::starter::DeckList = &[
    ("Dwarven Castle Guard", 4),
    ("Adelbert Steiner", 4),
    ("Gaelicat", 4),
    ("Snow Villiers", 4),
    ("Goobbue Gardener", 4),
    ("Gigantoad", 4),
    ("Jumbo Cactuar", 3),
    ("Iron Giant", 2),
    ("Windurst, Federation Center", 4),
    ("Adventurer's Inn", 2),
    ("Forest", 13),
    ("Plains", 12),
];

pub const DOMINION_UB: crate::starter::DeckList = &[
    ("Scorpion Sentinel", 4),
    ("Dragoon's Wyvern", 4),
    ("Iron Giant", 4),
    ("Overkill", 4),
    ("Sephiroth's Intervention", 4),
    ("Treno, Dark City", 4),
    ("Adventurer's Inn", 2),
    ("Island", 17),
    ("Swamp", 17),
];

pub const ALL_DECKS: &[(&str, crate::starter::DeckList)] =
    &[("fin-heroes", HEROES_GW), ("fin-dominion", DOMINION_UB)];

pub fn deck_by_name(name: &str) -> Option<crate::starter::DeckList> {
    ALL_DECKS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, d)| *d)
}

// ---------------------------------------------------------------- behaviors

struct NamedBehavior {
    /// Exact card name in the imported data.
    name: &'static str,
    make: fn() -> Box<dyn CardBehavior>,
}

/// Implemented FIN cards. Each entry is verified by a test below that pins the
/// implementation to the card's oracle text.
const BEHAVIORS: &[NamedBehavior] = &[
    // "Destroy target creature. You gain 2 life."
    NamedBehavior {
        name: "Sephiroth's Intervention",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::Creature)],
                effects: vec![
                    Effect::Destroy { what: Scope::Target(0) },
                    Effect::GainLife { amount: 2, to: Scope::You },
                ],
            }))
        },
    },
    // "Target creature gets -0/-9999 until end of turn."
    NamedBehavior {
        name: "Overkill",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::Creature)],
                effects: vec![Effect::PumpUntilEndOfTurn {
                    power: 0,
                    toughness: -9999,
                    what: Scope::Target(0),
                }],
            }))
        },
    },
    // "When this creature dies, create a 1/1 colorless Hero creature token."
    NamedBehavior {
        name: "Dwarven Castle Guard",
        make: || {
            Triggered::on(
                TriggerKind::Dies,
                vec![Effect::CreateToken { card_name: "Hero", count: 1, who: Scope::You }],
            )
        },
    },
    // "Flying / When this creature enters, create a 1/1 colorless Hero
    // creature token."
    NamedBehavior {
        name: "Dragoon's Wyvern",
        make: || {
            Triggered::on(
                TriggerKind::EntersBattlefield,
                vec![Effect::CreateToken { card_name: "Hero", count: 1, who: Scope::You }],
            )
        },
    },
    // "Target creature gets +3/+3 and gains trample until end of turn."
    NamedBehavior {
        name: "Blitzball Shot",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::Creature)],
                effects: vec![
                    Effect::PumpUntilEndOfTurn { power: 3, toughness: 3, what: Scope::Target(0) },
                    Effect::GrantKeywordsUntilEndOfTurn {
                        keywords: Keywords::TRAMPLE,
                        what: Scope::Target(0),
                    },
                ],
            }))
        },
    },
    // "Target creature you control gets +1/+1 and gains hexproof until end of
    // turn. Untap it."
    NamedBehavior {
        name: "Magic Damper",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::Creature).yours()],
                effects: vec![
                    Effect::PumpUntilEndOfTurn { power: 1, toughness: 1, what: Scope::Target(0) },
                    Effect::GrantKeywordsUntilEndOfTurn {
                        keywords: Keywords::HEXPROOF,
                        what: Scope::Target(0),
                    },
                    Effect::Untap { what: Scope::Target(0) },
                ],
            }))
        },
    },
    // "This spell can't be countered. / Return target nonland permanent to its
    // owner's hand. / Draw a card." (the counter clause is data)
    NamedBehavior {
        name: "Eject",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![TargetRequirement::new(TargetKind::NonlandPermanent)],
                effects: vec![
                    Effect::ReturnToHand { what: Scope::Target(0) },
                    Effect::DrawCards { count: 1, who: Scope::You },
                ],
            }))
        },
    },
    // "When this creature enters, mill three cards and you gain 3 life."
    NamedBehavior {
        name: "Shinra Reinforcements",
        make: || {
            Triggered::on(
                TriggerKind::EntersBattlefield,
                vec![
                    Effect::Mill { count: 3, who: Scope::You },
                    Effect::GainLife { amount: 3, to: Scope::You },
                ],
            )
        },
    },
    // "Target player draws two cards. Put a +1/+1 counter on up to one target
    // creature you control."
    NamedBehavior {
        name: "Combat Tutorial",
        make: || {
            Box::new(ScriptedCard(SpellScript {
                targets: vec![
                    TargetRequirement::new(TargetKind::Player),
                    TargetRequirement::new(TargetKind::Creature).yours().optional(),
                ],
                effects: vec![
                    Effect::DrawCards { count: 2, who: Scope::Target(0) },
                    Effect::PutPlusCounters { count: 1, what: Scope::Target(1) },
                ],
            }))
        },
    },
    // "Return up to two target creature cards from your graveyard to your hand."
    NamedBehavior {
        name: "Fight On!",
        make: || {
            Box::new(FilteredScript {
                script: SpellScript {
                    targets: vec![
                        TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional(),
                        TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional(),
                    ],
                    effects: vec![
                        Effect::ReturnToHand { what: Scope::Target(0) },
                        Effect::ReturnToHand { what: Scope::Target(1) },
                    ],
                },
                filters: vec![Some(is_creature_card), Some(is_creature_card)],
            })
        },
    },
    // "For each creature you control, create a 1/2 white Moogle creature token
    // with lifelink. Then creatures you control gain indestructible until end
    // of turn."
    NamedBehavior {
        name: "Moogles' Valor",
        make: || Box::new(MooglesValor),
    },
    // "Slash of Light deals damage equal to the number of creatures you control
    // plus the number of Equipment you control to target creature."
    NamedBehavior {
        name: "Slash of Light",
        make: || Box::new(SlashOfLight),
    },
    // "Judgment Bolt deals 5 damage to target creature and X damage to that
    // creature's controller, where X is the number of Equipment you control."
    NamedBehavior {
        name: "Judgment Bolt",
        make: || Box::new(JudgmentBolt),
    },
    // "Return target creature card from your graveyard to the battlefield with
    // two additional +1/+1 counters on it."
    NamedBehavior {
        name: "Evil Reawakened",
        make: || Box::new(EvilReawakened),
    },
    // "Create a token that's a copy of target artifact, creature, or land."
    NamedBehavior {
        name: "Relm's Sketching",
        make: || Box::new(RelmsSketching),
    },
    // "10,000 Needles — Whenever this creature attacks, it gets +9999/+0
    // until end of turn."
    NamedBehavior {
        name: "Jumbo Cactuar",
        make: || Box::new(TenThousandNeedles),
    },
    // "When this land enters, you gain 2 life. / {T}: Add {C}."
    // (the mana ability is data; only the trigger needs code)
    NamedBehavior {
        name: "Adventurer's Inn",
        make: || Box::new(AdventurersInn),
    },
    // "As long as you control seven or more lands, this creature gets +2/+2."
    NamedBehavior {
        name: "Gigantoad",
        make: || Box::new(SelfBuff(SelfBuffKind::Lands7 { power: 2, toughness: 2 })),
    },
    // "As long as you control seven or more lands, this creature gets +3/+0."
    NamedBehavior {
        name: "Scorpion Sentinel",
        make: || Box::new(SelfBuff(SelfBuffKind::Lands7 { power: 3, toughness: 0 })),
    },
    // "Flying, vigilance / As long as you control two or more artifacts, this
    // creature gets +2/+0."
    NamedBehavior {
        name: "Gaelicat",
        make: || Box::new(SelfBuff(SelfBuffKind::Artifacts2 { power: 2, toughness: 0 })),
    },
    // "Vigilance / Snow Villiers's power is equal to the number of creatures
    // you control." (base power imports as 0, so the bonus IS the count)
    NamedBehavior {
        name: "Snow Villiers",
        make: || Box::new(SelfBuff(SelfBuffKind::PowerPerYourCreature)),
    },
    // "Lifelink / Adelbert Steiner gets +1/+1 for each Equipment you control."
    NamedBehavior {
        name: "Adelbert Steiner",
        make: || Box::new(SelfBuff(SelfBuffKind::PerYourEquipment)),
    },
    // "Menace / Xande gets +1/+1 for each noncreature, nonland card in your
    // graveyard."
    NamedBehavior {
        name: "Xande, Dark Mage",
        make: || Box::new(SelfBuff(SelfBuffKind::PerGraveNoncreatureNonland)),
    },
    // "Flying / Particle Beam — When Cloud of Darkness enters, target creature
    // an opponent controls gets -X/-X until end of turn, where X is the number
    // of permanent cards in your graveyard."
    NamedBehavior {
        name: "Cloud of Darkness",
        make: || Box::new(ParticleBeam),
    },
    // "Whenever Rufus Shinra attacks, if you don't control a creature named
    // Darkstar, create Darkstar, a legendary 2/2 white and black Dog creature
    // token."
    NamedBehavior {
        name: "Rufus Shinra",
        make: || Box::new(RufusShinra),
    },
    // The 0/1 black Wizard token's own text: "Whenever you cast a noncreature
    // spell, this token deals 1 damage to each opponent."
    NamedBehavior {
        name: "Wizard",
        make: || {
            Triggered::on(
                TriggerKind::CastNoncreature,
                vec![Effect::DealDamage { amount: 1, to: Scope::Opponent }],
            )
        },
    },
    // "Prowess / Whenever Queen Brahne attacks, create a 0/1 black Wizard
    // creature token with ..." (prowess itself is generic engine data)
    NamedBehavior {
        name: "Queen Brahne",
        make: || {
            Triggered::on(
                TriggerKind::Attacks,
                vec![Effect::CreateToken { card_name: "Wizard", count: 1, who: Scope::You }],
            )
        },
    },
    // "When this creature enters, create a 0/1 black Wizard creature token
    // with ..."
    NamedBehavior {
        name: "Mysidian Elder",
        make: || {
            Triggered::on(
                TriggerKind::EntersBattlefield,
                vec![Effect::CreateToken { card_name: "Wizard", count: 1, who: Scope::You }],
            )
        },
    },
    // "Flying, deathtouch / Whenever you cast a noncreature spell, Black Waltz
    // No. 3 deals 2 damage to each opponent."
    NamedBehavior {
        name: "Black Waltz No. 3",
        make: || {
            Triggered::on(
                TriggerKind::CastNoncreature,
                vec![Effect::DealDamage { amount: 2, to: Scope::Opponent }],
            )
        },
    },
    // "You draw two cards and you lose 2 life. Create a 0/1 black Wizard
    // creature token with ... / Wizards you control get +1/+0 and gain lifelink
    // until end of turn."
    NamedBehavior {
        name: "Circle of Power",
        make: || Box::new(CircleOfPower),
    },
    // "Whenever you cast a noncreature spell, create a 1/1 colorless Hero
    // creature token. If four or more mana was spent to cast that spell, draw
    // two cards. If eight or more, sacrifice Tellah and it deals that much
    // damage to each opponent."
    NamedBehavior {
        name: "Tellah, Great Sage",
        make: || Box::new(Tellah),
    },
    // "Whenever you cast a noncreature spell, Shantotto gets +X/+0 until end of
    // turn, where X is the amount of mana spent to cast that spell. If X is 4
    // or more, draw a card."
    NamedBehavior {
        name: "Shantotto, Tactician Magician",
        make: || Box::new(Shantotto),
    },
    // "{1}{W}, {T}: Tap target nonenchantment creature."
    NamedBehavior {
        name: "Coeurl",
        make: || Box::new(Coeurl),
    },
    // "Deathtouch / {8}: Until end of turn, this creature gets +1/+1 for each
    // permanent card in your graveyard."
    NamedBehavior {
        name: "Gran Pulse Ochu",
        make: || Box::new(GranPulseOchu),
    },
    // "Flying, deathtouch / {3}, Sacrifice another creature or artifact: Draw
    // a card."
    NamedBehavior {
        name: "Ahriman",
        make: || Box::new(Ahriman),
    },
    // "Whenever you cast a noncreature spell, if at least four mana was spent
    // to cast it, put a +1/+1 counter on this creature. / Blow Up — {T},
    // Sacrifice this creature: It deals damage equal to its power to target
    // creature. Activate only as a sorcery."
    NamedBehavior {
        name: "Blazing Bomb",
        make: || Box::new(BlazingBomb),
    },
    // "{2}, {T}: Exile target card from a graveyard."
    NamedBehavior {
        name: "Magic Pot",
        make: || Box::new(MagicPot),
    },
    // "{T}: Add {C}{C}. / {2}, {T}, Pay 1 life: Tap target nonland permanent."
    // (the mana half is data)
    NamedBehavior {
        name: "Ring of the Lucii",
        make: || Box::new(RingOfTheLucii),
    },
    // "Rat Tail — When this creature dies, create a Treasure token."
    NamedBehavior {
        name: "Undercity Dire Rat",
        make: || {
            Triggered::on(
                TriggerKind::Dies,
                vec![Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You }],
            )
        },
    },
    // The Job cycle: "Job select / Equipped creature gets ... and is a <class>
    // in addition to its other types. / Equip {N}".
    NamedBehavior {
        name: "Monk's Fist",
        make: || Box::new(Equipment::job("{2}", (1, 0), "Monk")),
    },
    NamedBehavior {
        name: "Warrior's Sword",
        make: || Box::new(Equipment::job("{5}", (3, 2), "Warrior")),
    },
    NamedBehavior {
        name: "Bard's Bow",
        make: || {
            let mut e = Equipment::job("{6}", (2, 2), "Bard");
            e.grants = Keywords::REACH;
            Box::new(e)
        },
    },
    NamedBehavior {
        name: "Samurai's Katana",
        make: || {
            let mut e = Equipment::job("{5}", (2, 2), "Samurai");
            e.grants = Keywords::TRAMPLE.union(Keywords::HASTE);
            Box::new(e)
        },
    },
    // "+1/+0, Knight; During your turn, equipped creature has flying."
    NamedBehavior {
        name: "Dragoon's Lance",
        make: || {
            let mut e = Equipment::job("{4}", (1, 0), "Knight");
            e.grants_your_turn = Keywords::FLYING;
            Box::new(e)
        },
    },
    // "+2/+2 for each artifact you control, Artificer."
    NamedBehavior {
        name: "Machinist's Arsenal",
        make: || {
            let mut e = Equipment::job("{4}", (0, 0), "Artificer");
            e.pt_per_your_artifact = (2, 2);
            Box::new(e)
        },
    },
    // "has 'Whenever you cast a noncreature spell, this creature gets +2/+0
    // until end of turn' and is a Wizard".
    NamedBehavior {
        name: "Red Mage's Rapier",
        make: || {
            let mut e = Equipment::job("{3}", (0, 0), "Wizard");
            e.cast_pump = (2, 0);
            Box::new(e)
        },
    },
    // "+1/+0, 'Whenever you cast a noncreature spell, this creature deals 1
    // damage to each opponent,' Wizard".
    NamedBehavior {
        name: "Black Mage's Rod",
        make: || {
            let mut e = Equipment::job("{3}", (1, 0), "Wizard");
            e.cast_ping = 1;
            Box::new(e)
        },
    },
    // "+1/+1, 'Whenever this creature attacks, you gain 1 life,' Cleric".
    NamedBehavior {
        name: "White Mage's Staff",
        make: || {
            let mut e = Equipment::job("{3}", (1, 1), "Cleric");
            e.attack = AttackRider::GainLife(1);
            Box::new(e)
        },
    },
    // "+1/+0, 'Whenever this creature attacks, untap target attacking
    // creature,' Cleric".
    NamedBehavior {
        name: "Sage's Nouliths",
        make: || {
            let mut e = Equipment::job("{3}", (1, 0), "Cleric");
            e.attack = AttackRider::UntapTargetAttacker;
            Box::new(e)
        },
    },
    // "Whenever equipped creature attacks, destroy target creature an opponent
    // controls. / Equipped creature gets +7/+7. / Equip {7}".
    NamedBehavior {
        name: "Ultima Weapon",
        make: || {
            let mut e = Equipment::plain("{7}", (7, 7));
            e.attack = AttackRider::DestroyTargetOppCreature;
            Box::new(e)
        },
    },
    // "When this Equipment enters, it deals 2 damage to any target. / +2/+1 /
    // Equip {2}".
    NamedBehavior {
        name: "Lion Heart",
        make: || Box::new(LionHeart),
    },
    // "Flash / When this Equipment enters, attach it to target creature you
    // control. That creature gains first strike until end of turn. / +1/+0 /
    // Equip {1}".
    NamedBehavior {
        name: "Coral Sword",
        make: || Box::new(CoralSword),
    },
    // "Landfall — Whenever a land you control enters, put a +1/+1 counter on
    // this creature."
    NamedBehavior {
        name: "Sazh's Chocobo",
        make: || Box::new(Landfall(LandfallKind::CounterSelf)),
    },
    // "Reach / Landfall — Whenever a land you control enters, this creature
    // deals 1 damage to each opponent."
    NamedBehavior {
        name: "Sabotender",
        make: || Box::new(Landfall(LandfallKind::PingOpponents)),
    },
    // "Whenever another creature you control enters, this creature gets +1/+1
    // until end of turn."
    NamedBehavior {
        name: "Loporrit Scout",
        make: || Box::new(LoporritScout),
    },
    // "Vigilance, lifelink / Whenever you gain life, put a +1/+1 counter on
    // each Cleric you control."
    NamedBehavior {
        name: "Minwu, White Mage",
        make: || Box::new(Minwu),
    },
    // "Whenever you gain life, put a charge counter on Excalibur II. /
    // Equipped creature gets +1/+1 for each charge counter on Excalibur II. /
    // Equip {3}".
    NamedBehavior {
        name: "Excalibur II",
        make: || Box::new(ExcaliburII),
    },
    // "Whenever this creature or another creature or artifact you control
    // dies, target opponent loses 1 life and you gain 1 life."
    NamedBehavior {
        name: "Al Bhed Salvagers",
        make: || Box::new(AlBhedSalvagers),
    },
    // "Vigilance / When Sephiroth enters, creatures your opponents control get
    // -2/-2 until end of turn. / Whenever a creature an opponent controls
    // dies, put a +1/+1 counter on Sephiroth."
    NamedBehavior {
        name: "Sephiroth, Planet's Heir",
        make: || Box::new(SephirothPlanetsHeir),
    },
    // "When Ultimecia enters, tap all creatures your opponents control. /
    // Whenever a creature you control deals combat damage to a player, draw a
    // card."
    NamedBehavior {
        name: "Ultimecia, Temporal Threat",
        make: || Box::new(Ultimecia),
    },
    // "Job select / +1/+1, 'Whenever this creature deals combat damage to a
    // player, draw a card,' Rogue."
    NamedBehavior {
        name: "Thief's Knife",
        make: || Box::new(ThiefsKnife),
    },
    // The landfall Bird token's own text.
    NamedBehavior {
        name: "Bird",
        make: || Box::new(BirdToken),
    },
    // Summon: Primal Odin — I destroy; II win-on-damage; III draw 2, drain 2.
    NamedBehavior {
        name: "Summon: Primal Odin",
        make: || Box::new(SummonOdin),
    },
    // Summon: Esper Ramuh — I graveyard-scaled bolt; II,III Wizards +1/+0.
    NamedBehavior {
        name: "Summon: Esper Ramuh",
        make: || Box::new(SummonRamuh),
    },
    // Summon: Titan — I mill 5; II mass land reanimation; III pump by lands.
    NamedBehavior {
        name: "Summon: Titan",
        make: || Box::new(SummonTitan),
    },
    // Summon: Choco/Mog — I-IV other creatures +1/+0 until end of turn.
    NamedBehavior {
        name: "Summon: Choco/Mog",
        make: || Box::new(SummonChocoMog),
    },
    // Summon: Primal Garuda — I 4 damage to tapped; II,III pump + flying.
    NamedBehavior {
        name: "Summon: Primal Garuda",
        make: || Box::new(SummonGaruda),
    },
    // Summon: Fat Chocobo — I Bird token; II-IV mass trample.
    NamedBehavior {
        name: "Summon: Fat Chocobo",
        make: || Box::new(SummonFatChocobo),
    },
    // Summon: Bahamut — I,II destroy up to one; III draw 2; IV Mega Flare.
    NamedBehavior {
        name: "Summon: Bahamut",
        make: || Box::new(SummonBahamut),
    },
    // "When Exdeath enters, you gain 3 life. / At the beginning of your end
    // step, if there are six or more permanent cards in your graveyard,
    // transform Exdeath."
    NamedBehavior {
        name: "Exdeath, Void Warlock",
        make: || Box::new(Exdeath),
    },
    // Back face: "Trample / Neo Exdeath's power is equal to the number of
    // permanent cards in your graveyard."
    NamedBehavior {
        name: "Neo Exdeath, Dimension's End",
        make: || Box::new(SelfBuff(SelfBuffKind::PowerPerGravePermanent)),
    },
    // "At the beginning of your upkeep, reveal the top card of your library
    // and put that card into your hand. You lose life equal to its mana value."
    NamedBehavior {
        name: "Dark Confidant",
        make: || Box::new(DarkConfidant),
    },
    // "Create four 1/1 colorless Hero creature tokens. Then put a +1/+1
    // counter on each creature you control."
    NamedBehavior {
        name: "The Crystal's Chosen",
        make: || Box::new(CrystalsChosen),
    },
    // "Trample / Landfall — Whenever a land you control enters, double Tifa
    // Lockhart's power until end of turn."
    NamedBehavior {
        name: "Tifa Lockhart",
        make: || Box::new(TifaLockhart),
    },
    // "Haste / Selfie Shot — Whenever you cast a noncreature spell, if at
    // least four mana was spent to cast it, create a Treasure token."
    NamedBehavior {
        name: "Prompto Argentum",
        make: || Box::new(Prompto),
    },
    // "Target creature gets +2/+2 until end of turn. If you control three or
    // more creatures, it gets +4/+4 until end of turn instead."
    NamedBehavior {
        name: "You're Not Alone",
        make: || Box::new(YoureNotAlone),
    },
    // "Reach / Whenever Barret Wallace attacks, it deals damage equal to the
    // number of equipped creatures you control to defending player."
    NamedBehavior {
        name: "Barret Wallace",
        make: || Box::new(BarretWallace),
    },
    // "Flash / When this artifact enters, draw a card. / {2}, {T}, Sacrifice
    // this artifact: You gain 3 life."
    NamedBehavior {
        name: "Instant Ramen",
        make: || Box::new(InstantRamen),
    },
    // "Trample / At the beginning of your end step, if this creature didn't
    // enter the battlefield this turn, return it to its owner's hand."
    NamedBehavior {
        name: "Cactuar",
        make: || Box::new(Cactuar),
    },
    // "When this creature enters, each opponent discards a card."
    NamedBehavior {
        name: "Hecteyes",
        make: || Box::new(Hecteyes),
    },
    // "Target opponent sacrifices a creature of their choice. / Create a 0/1
    // black Wizard creature token with ..."
    NamedBehavior {
        name: "Cornered by Black Mages",
        make: || Box::new(CorneredByBlackMages),
    },
    // "{1}, {T}: Draw a card, then discard a card. / {7}, {T}, Sacrifice this
    // creature: Draw three cards. This ability costs {1} less to activate for
    // each Town you control."
    NamedBehavior {
        name: "Qiqirn Merchant",
        make: || Box::new(QiqirnMerchant),
    },
    // "Menace / I, II, III — You draw a card and you lose 1 life. / IV — Each
    // opponent sacrifices a creature of their choice and loses 3 life."
    NamedBehavior {
        name: "Summon: Anima",
        make: || Box::new(SummonAnima),
    },
    // "I, II — You may discard a card. If you do, draw a card. / III, IV —
    // Add {R}."
    NamedBehavior {
        name: "Summon: G.F. Ifrit",
        make: || Box::new(SummonIfrit),
    },
    // "Flying / Whenever this creature attacks, surveil 1."
    NamedBehavior {
        name: "Il Mheg Pixie",
        make: || Box::new(IlMhegPixie),
    },
    // "{2}, {T}: Surveil 1. / {6}, {T}, Sacrifice Lunatic Pandora: Destroy
    // target nonland permanent."
    NamedBehavior {
        name: "Lunatic Pandora",
        make: || Box::new(LunaticPandora),
    },
    // "{1}, {T}, Sacrifice: search your library for a basic land card, reveal
    // it, put it into your hand, then shuffle. / {3}, ...: any land card."
    NamedBehavior {
        name: "World Map",
        make: || Box::new(WorldMap),
    },
    // "Haste / When this creature enters, destroy target land. Its controller
    // may search their library for a basic land card, put it onto the
    // battlefield tapped, then shuffle."
    NamedBehavior {
        name: "Sandworm",
        make: || Box::new(Sandworm),
    },
    // "Choose one — • Suplex deals 3 damage to target creature. If that
    // creature would die this turn, exile it instead. • Exile target
    // artifact."
    NamedBehavior {
        name: "Suplex",
        make: || Box::new(Suplex),
    },
    // "Tiered (Choose one additional cost.) • Thunder — {0} — deals 2 damage
    // to target creature. • Thundara — {3} — 4 damage. • Thundaga — {5}{R} —
    // 8 damage."
    NamedBehavior {
        name: "Thunder Magic",
        make: || Box::new(ThunderMagic),
    },
    // "{1}{W}, {T}, Exile this artifact: Choose one — • Return target
    // creature card with mana value 4 or less from your graveyard to the
    // battlefield tapped. • Exile target Skeleton, Spirit, or Zombie."
    NamedBehavior {
        name: "Phoenix Down",
        make: || Box::new(PhoenixDown),
    },
    // "Trample / When this creature enters, choose one — • Destroy target
    // artifact or enchantment. • Draw a card."
    NamedBehavior {
        name: "Coliseum Behemoth",
        make: || Box::new(ColiseumBehemoth),
    },
    // "Choco-Comet deals X damage to any target. / Create a 2/2 green Bird
    // creature token with [the landfall pump]."
    NamedBehavior {
        name: "Choco-Comet",
        make: || Box::new(ChocoComet),
    },
    // "Counter target spell unless its controller pays {X}. If that spell is
    // countered this way, exile it instead."
    NamedBehavior {
        name: "Syncopate",
        make: || Box::new(Syncopate),
    },
    // "Kicker—Sacrifice an artifact or creature. / Target creature gets -2/-2
    // until end of turn. If this spell was kicked, -6/-6 instead."
    NamedBehavior {
        name: "Vayne's Treachery",
        make: || Box::new(VaynesTreachery),
    },
    // "Kicker—Return a land you control to its owner's hand. / Target creature
    // you control deals damage equal to its power to target creature an
    // opponent controls; twice that much if kicked."
    NamedBehavior {
        name: "Chocobo Kick",
        make: || Box::new(ChocoboKick),
    },
    // "Trample, haste / Mountaincycling {2}" (keywords are data).
    NamedBehavior {
        name: "Hill Gigas",
        make: || WithCycling::land("{2}", "Mountain", None),
    },
    // "Trample / When this creature enters, you gain 3 life. /
    // Forestcycling {2}"
    NamedBehavior {
        name: "Balamb T-Rexaur",
        make: || {
            WithCycling::land(
                "{2}",
                "Forest",
                Some(Triggered::on(
                    TriggerKind::EntersBattlefield,
                    vec![Effect::GainLife { amount: 3, to: Scope::You }],
                )),
            )
        },
    },
    // "Flying / When this creature enters, put a +1/+1 counter on target
    // creature. / Plainscycling {2}"
    NamedBehavior {
        name: "Cloudbound Moogle",
        make: || {
            WithCycling::land(
                "{2}",
                "Plains",
                Some(Box::new(Triggered {
                    kind: TriggerKind::EntersBattlefield,
                    effects: vec![Effect::PutPlusCounters { count: 1, what: Scope::Target(0) }],
                    targets: vec![TargetRequirement::new(TargetKind::Creature)],
                })),
            )
        },
    },
    // "Bad Breath — When this creature enters, each opponent discards a card,
    // loses 2 life, and exiles the top three cards of their library. /
    // Swampcycling {2}"
    NamedBehavior {
        name: "Malboro",
        make: || WithCycling::land("{2}", "Swamp", Some(Box::new(Malboro))),
    },
    // "Whenever you cast a noncreature spell, if at least four mana was spent
    // to cast it, tap target creature an opponent controls and put a stun
    // counter on it. / ... if at least eight mana ..., put eight +1/+1
    // counters on Ultros."
    NamedBehavior {
        name: "Ultros, Obnoxious Octopus",
        make: || Box::new(Ultros),
    },
    // "White spells you cast cost {1} less to cast. / If you would gain
    // life, you gain twice that much life instead. / {4}{W}{W}, {T}:
    // Creatures you control gain flying and lifelink until end of turn."
    NamedBehavior {
        name: "The Wind Crystal",
        make: || Box::new(WindCrystal),
    },
    // "Green spells ... {1} less. / If one or more +1/+1 counters would be
    // put on a creature you control, twice that many instead. / {4}{G}{G},
    // {T}: Distribute two +1/+1 counters among one or two target creatures
    // you control."
    NamedBehavior {
        name: "The Earth Crystal",
        make: || Box::new(EarthCrystal),
    },
    // "Blue spells ... {1} less. / If an opponent would mill one or more
    // cards, they mill that many cards plus four instead. / {4}{U}{U}, {T}:
    // Each opponent mills cards equal to the number of cards in your hand."
    NamedBehavior {
        name: "The Water Crystal",
        make: || Box::new(WaterCrystal),
    },
    // "Red spells ... {1} less. / Creatures you control have haste. /
    // {4}{R}{R}, {T}: Create a token that's a copy of target creature you
    // control. Sacrifice it at the beginning of the next end step."
    NamedBehavior {
        name: "The Fire Crystal",
        make: || Box::new(FireCrystal),
    },
    // "Black spells ... {1} less. / If a nontoken creature an opponent
    // controls would die, instead exile it and you gain 2 life. / {4}{B}{B},
    // {T}: Put target creature card exiled with The Darkness Crystal onto
    // the battlefield tapped under your control with two additional +1/+1
    // counters on it."
    NamedBehavior {
        name: "The Darkness Crystal",
        make: || Box::new(DarknessCrystal),
    },
    // "Affinity for artifacts / Flying / When this creature enters,
    // surveil 2."
    NamedBehavior {
        name: "Valkyrie Aerial Unit",
        make: || Box::new(ValkyrieAerialUnit),
    },
    // "Affinity for Birds / When Bartz and Boko enters, each other Bird you
    // control deals damage equal to its power to target creature an opponent
    // controls."
    NamedBehavior {
        name: "Bartz and Boko",
        make: || Box::new(BartzAndBoko),
    },
    // "This spell costs {1} less to cast for each permanent card in your
    // graveyard. / Reach / Immune — Prevent all combat damage that would be
    // dealt to Diamond Weapon."
    NamedBehavior {
        name: "Diamond Weapon",
        make: || Box::new(DiamondWeapon),
    },
    // "Affinity for Towns / Draw four cards."
    NamedBehavior {
        name: "Travel the Overworld",
        make: || Box::new(TravelTheOverworld),
    },
    // "This spell costs {2} less to cast if it targets a tapped creature. /
    // Destroy target nonland permanent."
    NamedBehavior {
        name: "Fate of the Sun-Cryst",
        make: || Box::new(FateOfTheSunCryst),
    },
    // "Choose one — • Take the Elevator — Create three 1/1 colorless Hero
    // creature tokens. • Take 59 Flights of Stairs — Tap up to three target
    // creatures. Put a stun counter on one of them."
    NamedBehavior {
        name: "Aerith Rescue Mission",
        make: || Box::new(AerithRescueMission),
    },
    // "Tiered ... • Fire — {0} — 1 damage to each creature. • Fira — {2} —
    // 2. • Firaga — {5} — 3."
    NamedBehavior {
        name: "Fire Magic",
        make: || Box::new(FireMagic),
    },
    // "Equipped creature has base power and toughness X/X, where X is your
    // life total. / Equip {5}"
    NamedBehavior {
        name: "Aettir and Priwen",
        make: || Box::new(AettirAndPriwen),
    },
    // "Defender, menace / As long as this creature has a counter on it, it
    // can attack as though it didn't have defender. / {5}{B}: Put two +1/+1
    // counters on this creature."
    NamedBehavior {
        name: "Demon Wall",
        make: || Box::new(DemonWall),
    },
    // "{0}: Add X mana in any combination of {U} and/or {R}, where X is
    // Vivi's power. Activate only during your turn and only once each turn.
    // / Whenever you cast a noncreature spell, put a +1/+1 counter on Vivi
    // and it deals 1 damage to each opponent."
    NamedBehavior {
        name: "Vivi Ornitier",
        make: || Box::new(Vivi),
    },
    // "Flash / When Ambrosia enters, you may return another permanent you
    // control to its owner's hand. / Landfall — +1/+0 until end of turn."
    NamedBehavior {
        name: "Ambrosia Whiteheart",
        make: || Box::new(Ambrosia),
    },
    // "Flying / You may look at the top card of your library any time. / As
    // long as The Lunar Whale attacked this turn, you may play the top card
    // of your library. / Crew 1"
    NamedBehavior {
        name: "The Lunar Whale",
        make: || Box::new(LunarWhale),
    },
    // "You may play lands and cast Bird spells from the top of your library.
    // / If a land or Bird you control entering the battlefield causes a
    // triggered ability of a permanent you control to trigger, that ability
    // triggers an additional time."
    NamedBehavior {
        name: "Traveling Chocobo",
        make: || Box::new(TravelingChocobo),
    },
    // "Choose one — • Exile the top two cards of your library. You may play
    // those cards until your next end step. • One or two target creatures
    // each get +2/+0 until end of turn."
    NamedBehavior {
        name: "Opera Love Song",
        make: || Box::new(OperaLoveSong),
    },
    // "Target creature gets +3/+1 and gains haste until end of turn. Exile
    // the top card of your library. You may play it until your next end
    // step."
    NamedBehavior {
        name: "Haste Magic",
        make: || Box::new(HasteMagic),
    },
    // "Lifelink / You may cast artifact spells from your graveyard by paying
    // 3 life in addition ... that artifact enters with a finality counter."
    NamedBehavior {
        name: "Noctis, Prince of Lucis",
        make: || Box::new(Noctis),
    },
    // "You may play an additional land ... / +1/+0 for each land you
    // control. / At the beginning of your end step, return a land you
    // control to its owner's hand."
    NamedBehavior {
        name: "Zell Dincht",
        make: || Box::new(ZellDincht),
    },
    // "Destroy target creature an opponent controls. Then draw a card for
    // each creature that died this turn."
    NamedBehavior {
        name: "Deadly Embrace",
        make: || Box::new(DeadlyEmbrace),
    },
    // "When this creature enters, you lose 1 life and create a Treasure. /
    // Whenever this creature attacks, you may sacrifice another creature or
    // artifact. If you do, surveil 2."
    NamedBehavior {
        name: "Namazu Trader",
        make: || Box::new(NamazuTrader),
    },
    // "This artifact enters tapped. / {5}, {T}, Exile this artifact: Shuffle
    // all nonland cards from your graveyard into your library. You gain life
    // equal to the number of cards shuffled ..."
    NamedBehavior {
        name: "Elixir",
        make: || Box::new(Elixir),
    },
    // "As an additional cost ..., sacrifice a legendary creature or pay {2}.
    // / Counter target activated ability, triggered ability, or noncreature
    // spell."
    NamedBehavior {
        name: "Louisoix's Sacrifice",
        make: || Box::new(LouisoixsSacrifice),
    },
    // "Whenever an artifact you control enters, surveil 1. / At the
    // beginning of your end step, if you control four or more artifacts,
    // return target creature card from your graveyard to your hand. Then if
    // eight or more, each opponent loses life equal to that card's power."
    NamedBehavior {
        name: "Golbez, Crystal Collector",
        make: || Box::new(Golbez),
    },
    // "+1/+0 as long as you control another artifact. / {2}{W}: Search your
    // library for a card named Magitek Infantry, put it onto the battlefield
    // tapped, then shuffle."
    NamedBehavior {
        name: "Magitek Infantry",
        make: || Box::new(MagitekInfantry),
    },
    // "When this creature enters, search your library and/or graveyard for
    // an artifact card with mana value 2 or less ... If you search your
    // library this way, shuffle."
    NamedBehavior {
        name: "Delivery Moogle",
        make: || Box::new(DeliveryMoogle),
    },
    // "Reach / The Allagan Eye — Whenever one or more other creatures and/or
    // artifacts you control die, draw a card. Triggers only once each turn."
    NamedBehavior {
        name: "G'raha Tia",
        make: || Box::new(GrahaTia),
    },
    // "Lifelink / At the beginning of your end step, each opponent mills X
    // cards, where X is the amount of life you gained this turn."
    NamedBehavior {
        name: "Hope Estheim",
        make: || Box::new(HopeEstheim),
    },
    // "Job select / +3/+0, Knight / Chaosbringer — Equip—Pay 3 life.
    // Activate only once each turn."
    NamedBehavior {
        name: "Dark Knight's Greatsword",
        make: || Box::new(DarkKnightsGreatsword::new()),
    },
    // "When Sazh enters, you may search for a Bird or basic land card ... /
    // Whenever Sazh attacks, put a +1/+1 counter on target creature, then
    // double the number of +1/+1 counters on that creature."
    NamedBehavior {
        name: "Sazh Katzroy",
        make: || Box::new(SazhKatzroy),
    },
    // "Vigilance, menace, trample, reach, haste / When Ragnarok dies,
    // destroy target permanent and return target nonlegendary permanent
    // card from your graveyard to the battlefield."
    NamedBehavior {
        name: "Ragnarok, Divine Deliverance",
        make: || Box::new(RagnarokDD),
    },
    // "Search your library for up to two basic land cards and/or Town cards
    // with different names, put them onto the battlefield tapped, then
    // shuffle."
    NamedBehavior {
        name: "Reach the Horizon",
        make: || Box::new(ReachTheHorizon),
    },
    // "Choose target spell. Surveil 2, then counter the chosen spell unless
    // its controller pays {1} for each card in your graveyard."
    NamedBehavior {
        name: "Swallowed by Leviathan",
        make: || Box::new(SwallowedByLeviathan),
    },
    // "Menace / Whenever another creature or artifact you control dies, put
    // a +1/+1 counter on Judge Magister Gabranth."
    NamedBehavior {
        name: "Judge Magister Gabranth",
        make: || Box::new(Gabranth),
    },
    // "Whenever you cast a noncreature spell, if at least four mana was
    // spent to cast it, put a +1/+1 counter on this creature and it can't be
    // blocked this turn."
    NamedBehavior {
        name: "Sahagin",
        make: || Box::new(Sahagin),
    },
    // "Ward—Pay life equal to Raubahn's power. / Whenever Raubahn attacks,
    // attach up to one target Equipment you control to target attacking
    // creature."
    NamedBehavior {
        name: "Raubahn, Bull of Ala Mhigo",
        make: || Box::new(Raubahn),
    },
    // "During your turn, Yuna and enchantment creatures you control have
    // trample, lifelink, and ward {2}. / At the beginning of your end step,
    // return up to one target enchantment card from your graveyard to the
    // battlefield with a finality counter on it."
    NamedBehavior {
        name: "Yuna, Hope of Spira",
        make: || Box::new(Yuna),
    },
    // "Job select / Equipped creature gets +2/+1, has ward {1}, and is a
    // Knight in addition to its other types. / Equip {4}"
    NamedBehavior {
        name: "Paladin's Arms",
        make: || Box::new(PaladinsArms::new()),
    },
    // "When Cloud enters, search your library for an Equipment card ... /
    // As long as Cloud is equipped, if a triggered ability of Cloud or an
    // Equipment attached to it triggers, that ability triggers an
    // additional time."
    NamedBehavior {
        name: "Cloud, Midgar Mercenary",
        make: || Box::new(CloudMidgar),
    },
    // "Whenever you attack, target attacking equipped creature gains menace
    // until end of turn."
    NamedBehavior {
        name: "Item Shopkeep",
        make: || Box::new(ItemShopkeep),
    },
    // "Light of Judgment deals 6 damage to target creature. Destroy up to
    // one Equipment attached to that creature."
    NamedBehavior {
        name: "Light of Judgment",
        make: || Box::new(LightOfJudgment),
    },
    // "Double strike / Whenever Giott or another Dwarf you control enters
    // and whenever an Equipment you control enters, you may discard a card.
    // If you do, draw a card."
    NamedBehavior {
        name: "Giott, King of the Dwarves",
        make: || Box::new(Giott),
    },
    // "Vigilance / At the beginning of combat on your turn, you may attach
    // any number of Equipment you control to target creature you control."
    NamedBehavior {
        name: "Beatrix, Loyal General",
        make: || Box::new(Beatrix),
    },
    // "Create a 2/2 green Bird ... / Flashback {6}{G}"
    NamedBehavior {
        name: "Gysahl Greens",
        make: || {
            Box::new(Flashbacked {
                fb: "{6}{G}",
                script: SpellScript {
                    targets: vec![],
                    effects: vec![Effect::CreateToken { card_name: "Bird", count: 1, who: Scope::You }],
                },
            })
        },
    },
    // "Attacking creatures get +2/+0 until end of turn. / Flashback {2}{W}{W}"
    NamedBehavior {
        name: "Auron's Inspiration",
        make: || Box::new(AuronsInspiration),
    },
    // "As an additional cost ..., discard a card. / Draw two cards. /
    // Flashback {3}{R}"
    NamedBehavior {
        name: "Laughing Mad",
        make: || Box::new(LaughingMad),
    },
    // "Surveil 1, then draw a card. / Flashback {3}{U}"
    NamedBehavior {
        name: "Dreams of Laguna",
        make: || Box::new(DreamsOfLaguna),
    },
    // "Look at the top three ...; one to hand, the rest to the graveyard. /
    // Flashback {6}{B}"
    NamedBehavior {
        name: "Resentful Revelation",
        make: || Box::new(ResentfulRevelation),
    },
    // "Create a 3/3 blue Robot Warrior artifact creature token; +2 counters
    // if cast from a graveyard. / Flashback {5}{U}"
    NamedBehavior {
        name: "Retrieve the Esper",
        make: || Box::new(RetrieveTheEsper),
    },
    // "Search for a Mountain, then the landfall Bird. / Flashback {5}{R}"
    NamedBehavior {
        name: "Call the Mountain Chocobo",
        make: || Box::new(CallTheMountainChocobo),
    },
    // "Two tapped 2/2 Horrors — or graveyard-many when flashbacked. /
    // Flashback {4}{B}{B}"
    NamedBehavior {
        name: "The Final Days",
        make: || Box::new(TheFinalDays),
    },
    // "Chosen creature burns each other creature; from the grave, remake
    // your hand. / Flashback {5}{R}{R}"
    NamedBehavior {
        name: "Nibelheim Aflame",
        make: || Box::new(NibelheimAflame),
    },
    // "Vehicle to hand — battlefield if cast from a graveyard. / Flashback
    // {4}{W}{W}{W}"
    NamedBehavior {
        name: "From Father to Son",
        make: || Box::new(FromFatherToSon),
    },
    // "Return target instant or sorcery card from your graveyard or exiled
    // card with flashback you own to your hand. Add {R}. / Flashback {4}{R}"
    NamedBehavior {
        name: "Sorceress's Schemes",
        make: || Box::new(SorceresssSchemes),
    },
    // "Shuffle, mill four, deploy the milled creatures hastily, return them
    // at the next end step. / Flashback {6}{R}{R}"
    NamedBehavior {
        name: "Random Encounter",
        make: || Box::new(RandomEncounter),
    },
    // "Tiered ... • Somersault — +2/+2. • Meteor Strikes — double P/T. •
    // Final Heaven — triple P/T, all until end of turn."
    NamedBehavior {
        name: "Tifa's Limit Break",
        make: || Box::new(TifasLimitBreak),
    },
    // "Tiered ... • Cure — target permanent gains hexproof and
    // indestructible until end of turn. • Cura — that plus 3 life. •
    // Curaga — your whole board plus 6 life."
    NamedBehavior {
        name: "Restoration Magic",
        make: || Box::new(RestorationMagic),
    },
    // "Choose one — • Attack — a 2/2 Knight. • Ability — +0/+4. • Magic —
    // destroy target creature with power 4 or greater. • Item — gain 4."
    NamedBehavior {
        name: "Battle Menu",
        make: || Box::new(BattleMenu),
    },
    // "Tiered ... • Blizzard — bounce. • Blizzara — owner's choice of top or
    // bottom of their library. • Blizzaga — shuffled in."
    NamedBehavior {
        name: "Ice Magic",
        make: || Box::new(IceMagic),
    },
    // "Choose one — • All creatures get -1/-1 until end of turn. • Target
    // player reveals their hand. You choose an artifact or creature card
    // from it. That player discards that card."
    NamedBehavior {
        name: "Poison the Waters",
        make: || Box::new(PoisonTheWaters),
    },
    // "Choose one — • Creatures you control get +3/+3 until end of turn. •
    // Return up to two target permanent cards from your graveyard to your
    // hand."
    NamedBehavior {
        name: "Rydia's Return",
        make: || Box::new(RydiasReturn),
    },
    // "Return up to two target creature cards from your graveyard to your
    // hand."
    NamedBehavior {
        name: "Fight On!",
        make: || Box::new(FightOn),
    },
    // "When this Vehicle enters, create a 1/1 colorless Hero creature token. /
    // Crew 1"
    NamedBehavior {
        name: "Magitek Armor",
        make: || Box::new(MagitekArmor),
    },
    // "Flying / Crew 1" (the transformed face of Sidequest: Card Collection).
    NamedBehavior {
        name: "Magicked Card",
        make: || Box::new(MagickedCard),
    },
    // "When this enchantment enters, draw three cards, then discard two
    // cards. / At the beginning of your end step, if eight or more cards are
    // in your graveyard, transform this enchantment."
    NamedBehavior {
        name: "Sidequest: Card Collection",
        make: || Box::new(SidequestCardCollection),
    },
    // "Flying / Whenever Balamb Garden attacks, draw a card. / Crew 1"
    NamedBehavior {
        name: "Balamb Garden, Airborne",
        make: || Box::new(BalambGardenAirborne),
    },
    // "This land enters tapped. / {T}: Add {G} or {U}. / {5}{G}{U}, {T}:
    // Transform this land. This ability costs {1} less to activate for each
    // other Town you control."
    NamedBehavior {
        name: "Balamb Garden, SeeD Academy",
        make: || Box::new(BalambGardenSeeD),
    },
    // "Flying / Whenever this Vehicle attacks, draw a card, then discard a
    // card. / Crew 2"
    NamedBehavior {
        name: "Adventurer's Airship",
        make: || Box::new(AdventurersAirship),
    },
    // "Flying / Whenever you cast a noncreature spell, if at least four mana
    // was spent to cast it, The Prima Vista becomes an artifact creature
    // until end of turn. / Crew 2"
    NamedBehavior {
        name: "The Prima Vista",
        make: || Box::new(PrimaVista),
    },
    // "Trample / Sacrifice another artifact or creature: Put a +1/+1 counter
    // on this Vehicle. It becomes a Spirit artifact creature in addition to
    // its other types until end of turn."
    NamedBehavior {
        name: "Phantom Train",
        make: || Box::new(PhantomTrain),
    },
    // "{T}: Add {C}. / {1}, {T}: Add one mana of any color. / Cycling {2}"
    NamedBehavior {
        name: "Capital City",
        make: || WithCycling::plain("{2}", Some(Box::new(CapitalCity))),
    },
    // "Artifact creatures and Heroes you control get +1/+1 for each Artificer
    // you control and each Artificer card in your graveyard. / A deck can
    // have any number ... / Cycling {W}{U}"
    NamedBehavior {
        name: "Cid, Timeless Artificer",
        make: || WithCycling::plain("{W}{U}", Some(Box::new(Cid))),
    },
    // "When this creature enters, tap target artifact or creature an opponent
    // controls. Put a stun counter on it. / Islandcycling {2}"
    NamedBehavior {
        name: "Ice Flan",
        make: || WithCycling::land("{2}", "Island", Some(Box::new(IceFlan))),
    },
    // "This creature enters tapped with a stun counter on it. / Chef's Knife —
    // During your turn, this creature has first strike and deathtouch."
    NamedBehavior {
        name: "Tonberry",
        make: || Box::new(Tonberry),
    },
    // "Wave Cannon — When Omega enters, ... tap up to one target nonland
    // permanent that opponent controls. Put X stun counters on each of those
    // permanents and you gain X life, where X is the number of nonbasic lands
    // you control."
    NamedBehavior {
        name: "Omega, Heartless Evolution",
        make: || Box::new(Omega),
    },
    // "Reach / At the beginning of combat on your turn, put a +1/+1 counter
    // on target creature you control. It gains lifelink until end of turn."
    NamedBehavior {
        name: "Rosa, Resolute White Mage",
        make: || Box::new(Rosa),
    },
    // "I, II — Heavenly Strike — Tap target creature an opponent controls.
    // Put a stun counter on it. / III — Diamond Dust — Draw a card for each
    // tapped creature your opponents control."
    NamedBehavior {
        name: "Summon: Shiva",
        make: || Box::new(SummonShiva),
    },
    // "I-IV — Create three 2/2 white Knight creature tokens. / V — Ultimate
    // End — Other creatures you control get +2/+2 until end of turn. Put an
    // indestructible counter on each of them. / Indestructible"
    NamedBehavior {
        name: "Summon: Knights of Round",
        make: || Box::new(SummonKnightsOfRound),
    },
    // "Destroy target artifact, enchantment, or creature with flying. /
    // Cycling {2}"
    NamedBehavior {
        name: "Airship Crash",
        make: || {
            WithCycling::plain(
                "{2}",
                Some(Box::new(FilteredScript {
                    script: SpellScript {
                        targets: vec![TargetRequirement::new(TargetKind::Permanent)],
                        effects: vec![Effect::Destroy { what: Scope::Target(0) }],
                    },
                    filters: vec![Some(airship_crash_target)],
                })),
            )
        },
    },
    // "When Zidane enters, gain control of target creature an opponent
    // controls until end of turn. Untap it. It gains lifelink and haste
    // until end of turn. / Whenever an opponent gains control of a permanent
    // from you, you create a Treasure token."
    NamedBehavior {
        name: "Zidane, Tantalus Thief",
        make: || Box::new(ZidaneTantalusThief),
    },
    // "Gain control of target creature until end of turn. Untap that
    // creature. It gains haste until end of turn. You may attach an
    // Equipment you control to that creature. If you do, unattach it at the
    // beginning of the next end step."
    NamedBehavior {
        name: "Unexpected Request",
        make: || Box::new(UnexpectedRequest),
    },
    // "Choose target creature you control and target Equipment. Gain control
    // of that Equipment until end of turn. Attach it to the chosen creature.
    // When you lose control of that Equipment this turn, if it's attached to
    // a creature you control, unattach it."
    NamedBehavior {
        name: "Stolen Uniform",
        make: || Box::new(StolenUniform),
    },
    // "When Edgar enters, draw a card for each artifact you control. /
    // Two-Headed Coin — The first time you flip one or more coins each turn,
    // those coins come up heads and you win those flips."
    NamedBehavior {
        name: "Edgar, King of Figaro",
        make: || Box::new(EdgarKingOfFigaro),
    },
    // "{T}: Add {C}. / {2}, {T}: Flip a coin. If you win the flip, create a
    // Treasure token. / {3}, {T}, Sacrifice two artifacts: Draw a card."
    NamedBehavior {
        name: "The Gold Saucer",
        make: || Box::new(TheGoldSaucer),
    },
    // Token: "{2}, {T}, Sacrifice this token: You gain 3 life."
    NamedBehavior {
        name: "Food",
        make: || Box::new(FoodToken),
    },
    // "Whenever Ashe attacks, look at the top five cards of your library.
    // You may reveal an artifact card from among them and put it into your
    // hand. Put the rest on the bottom of your library in a random order."
    NamedBehavior {
        name: "Ashe, Princess of Dalmasca",
        make: || Box::new(AshePrincessOfDalmasca),
    },
    // "When Ignis enters, look at the top six cards of your library. You may
    // put a land card from among them onto the battlefield tapped. Put the
    // rest on the bottom of your library in a random order. / I've Come Up
    // with a New Recipe! — {1}{G}{U}, {T}: Exile target card from a
    // graveyard. If a creature card was exiled this way, create a Food
    // token."
    NamedBehavior {
        name: "Ignis Scientia",
        make: || Box::new(IgnisScientia),
    },
    // "Whenever Gilgamesh enters or attacks, look at the top six cards of
    // your library. You may put any number of Equipment cards from among
    // them onto the battlefield. Put the rest on the bottom of your library
    // in a random order. When you put one or more Equipment onto the
    // battlefield this way, you may attach one of them to a Samurai you
    // control."
    NamedBehavior {
        name: "Gilgamesh, Master-at-Arms",
        make: || Box::new(GilgameshMasterAtArms),
    },
    // "Haste / Whenever The Regalia attacks, reveal cards from the top of
    // your library until you reveal a land card. Put that card onto the
    // battlefield tapped and the rest on the bottom of your library in a
    // random order. / Crew 1"
    NamedBehavior {
        name: "The Regalia",
        make: || Box::new(TheRegalia),
    },
    // "Look at the top three cards of your library. You may reveal an
    // artifact, creature, or land card from among them and put it into your
    // hand. Put the rest on the bottom of your library in any order."
    NamedBehavior {
        name: "Commune with Beavers",
        make: || Box::new(CommuneWithBeavers),
    },
    // "Reveal the top five cards of your library. Put one of them into your
    // hand. Then choose an opponent. They put one on the bottom of your
    // library. Then you put one into your hand. Then they put one on the
    // bottom of your library. Put the other into your hand. /
    // Flashback {7}{U}{U}"
    NamedBehavior {
        name: "Memories Returning",
        make: || Box::new(MemoriesReturning),
    },
    // "Whenever an artifact you control enters, put a +1/+1 counter on
    // Tidus. / Whenever Tidus attacks, tap target creature an opponent
    // controls."
    NamedBehavior {
        name: "Tidus, Blitzball Star",
        make: || Box::new(TidusBlitzballStar),
    },
    // "Deathtouch, lifelink / Whenever Locke Cole deals combat damage to a
    // player, draw a card, then discard a card."
    NamedBehavior {
        name: "Locke Cole",
        make: || Box::new(LockeCole),
    },
    // "At the beginning of your upkeep, you may pay 1 life. If you do, draw
    // a card and put a +1/+1 counter on Seymour Flux."
    NamedBehavior {
        name: "Seymour Flux",
        make: || Box::new(SeymourFlux),
    },
    // "This land enters tapped unless it's your first, second, or third turn
    // of the game. / {T}: Add {C}. / {T}, Pay 1 life: Add one mana of any
    // color." (the {C} half is data)
    NamedBehavior {
        name: "Starting Town",
        make: || Box::new(StartingTown),
    },
    // "When this creature enters, mill four cards. You may put a land card
    // from among them into your hand. If you put a Town card into your hand
    // this way, you gain 2 life."
    NamedBehavior {
        name: "Town Greeter",
        make: || Box::new(TownGreeter),
    },
    // "Target creature you control deals X damage to any other target and
    // X damage to itself, where X is its power."
    NamedBehavior {
        name: "Self-Destruct",
        make: || Box::new(SelfDestruct),
    },
    // "Flying / Whenever another artifact you control enters, you may draw a
    // card. If you do, discard a card."
    NamedBehavior {
        name: "Rook Turret",
        make: || Box::new(RookTurret),
    },
    // "Lifelink / Whenever you gain life, put a +1/+1 counter on Aerith. /
    // When Aerith dies, put X +1/+1 counters on each legendary creature you
    // control, where X is the number of +1/+1 counters on Aerith."
    NamedBehavior {
        name: "Aerith Gainsborough",
        make: || Box::new(AerithGainsborough),
    },
    // "When Rinoa Heartilly enters, create Angelo, a legendary 1/1 green and
    // white Dog creature token. / Angelo Cannon — Whenever Rinoa attacks,
    // another target creature you control gets +1/+1 until end of turn for
    // each creature you control."
    NamedBehavior {
        name: "Rinoa Heartilly",
        make: || Box::new(RinoaHeartilly),
    },
    // "Landfall — Whenever a land you control enters, create a 2/2 green
    // Bird creature token with 'Whenever a land you control enters, this
    // token gets +1/+0 until end of turn.'"
    NamedBehavior {
        name: "Chocobo Racetrack",
        make: || {
            Triggered::on(
                TriggerKind::YourLandEnters,
                vec![Effect::CreateToken { card_name: "Bird", count: 1, who: Scope::You }],
            )
        },
    },
    // "When Gladiolus enters, search your library for a land card, put it
    // onto the battlefield tapped, then shuffle. / Landfall — Whenever a
    // land you control enters, another target creature you control gets
    // +2/+2 and gains trample until end of turn."
    NamedBehavior {
        name: "Gladiolus Amicitia",
        make: || Box::new(GladiolusAmicitia),
    },
    // "Lifelink / {2}, {T}: Target opponent gains control of another target
    // permanent you control. If they do, you draw a card." (two players:
    // the opponent target is the only legal choice, so it is implicit)
    NamedBehavior {
        name: "Stiltzkin, Moogle Merchant",
        make: || Box::new(StiltzkinMoogleMerchant),
    },
    // "Rough Divide — Whenever a creature you control attacks alone, it
    // gains double strike until end of turn. / Whenever Squall deals combat
    // damage to a player, return target permanent card with mana value 3 or
    // less from your graveyard to the battlefield."
    NamedBehavior {
        name: "Squall, SeeD Mercenary",
        make: || Box::new(SquallSeedMercenary),
    },
    // "{T}: Add X mana in any combination of {U} and/or {R}, where X is Vivi
    // Ornitier's power. / Whenever you cast a noncreature spell, put a +1/+1
    // counter on Vivi Ornitier and it deals 1 damage to each opponent."
    NamedBehavior {
        name: "A-Vivi Ornitier",
        make: || Box::new(AVivi),
    },
    // "{T}: Add one mana of any color. / GOOOOAAAALLL! — {T}, Sacrifice this
    // artifact: Draw two cards. Activate only if an opponent was dealt
    // combat damage by a legendary creature this turn." (the mana is data)
    NamedBehavior {
        name: "Blitzball",
        make: || Box::new(Blitzball),
    },
    // "Job select / Equipped creature gets +1/+1, is a Ninja in addition to
    // its other types, and has 'Whenever this creature deals combat damage
    // to a player, draw a card, then discard a card. That player loses life
    // equal to the discarded card's mana value.' / Mutsunokami — Equip {2}"
    NamedBehavior {
        name: "Ninja's Blades",
        make: || Box::new(NinjasBlades { inner: Equipment::job("{2}", (1, 1), "Ninja") }),
    },
    // "Job select / Equipped creature is a Shaman in addition to its other
    // types and has 'Whenever this creature attacks, you may put a creature
    // card from your hand onto the battlefield. If that card is an
    // enchantment card, it enters tapped and attacking.' / Abraxas —
    // Equip {3}"
    NamedBehavior {
        name: "Summoner's Grimoire",
        make: || Box::new(SummonersGrimoire { inner: Equipment::job("{3}", (0, 0), "Shaman") }),
    },
    // "Lifelink / Whenever Garnet attacks, you may remove a lore counter
    // from each of any number of Sagas you control. Put a +1/+1 counter on
    // Garnet for each lore counter removed this way."
    NamedBehavior {
        name: "Garnet, Princess of Alexandria",
        make: || Box::new(GarnetPrincessOfAlexandria),
    },
    // "Whenever one or more Birds you control attack, look at that many
    // cards from the top of your library. You may put one of them into your
    // hand. Then put any number of land cards from among them onto the
    // battlefield tapped and the rest into your graveyard. / Landfall —
    // Whenever a land you control enters, Choco gets +1/+0 until end of
    // turn."
    NamedBehavior {
        name: "Choco, Seeker of Paradise",
        make: || Box::new(ChocoSeekerOfParadise),
    },
    // "Flying / Whenever Sin enters or attacks, exile a permanent card from
    // your graveyard at random, then create a tapped token that's a copy of
    // that card. If the exiled card is a land card, repeat this process."
    NamedBehavior {
        name: "Sin, Spira's Punishment",
        make: || Box::new(SinSpirasPunishment),
    },
    // "Demons you control have menace, lifelink, and haste. / Starscourge —
    // At the beginning of combat on your turn, exile up to one target
    // creature card from a graveyard. If you exiled a card this way, create
    // a token that's a copy of that card, except it's a 5/5 black Demon."
    NamedBehavior {
        name: "Ardyn, the Usurper",
        make: || Box::new(ArdynTheUsurper),
    },
    // "{T}, Exile this artifact: Add {U}. When you next cast an instant or
    // sorcery spell this turn, copy that spell. You may choose new targets
    // for the copy."
    NamedBehavior {
        name: "Ether",
        make: || Box::new(Ether),
    },
    // "I — Surveil 1. / II — Double — When you next cast an instant or
    // sorcery spell this turn, copy it. You may choose new targets for the
    // copy. / III — Triple — ... copy it twice. ..."
    NamedBehavior {
        name: "Summon: G.F. Cerberus",
        make: || Box::new(SummonGfCerberus),
    },
    // "I — Crescent Fang — Search your library for a basic land card, put it
    // onto the battlefield tapped, then shuffle. / II — Heavenward Howl —
    // When you next cast a creature spell this turn, that creature enters
    // with an additional +1/+1 counter on it. / III — Ecliptic Growl — Draw
    // a card if you control the creature with the greatest power or tied
    // for the greatest power."
    NamedBehavior {
        name: "Summon: Fenrir",
        make: || Box::new(SummonFenrir),
    },
    // "I — Chain — Exile the top card of your library. During any turn you
    // put a lore counter on this Saga, you may play that card. / II, III —
    // Gestalt Mode — When you next cast a creature spell this turn, it
    // gains haste until end of turn."
    NamedBehavior {
        name: "Summon: Brynhildr",
        make: || Box::new(SummonBrynhildr),
    },
    // "This creature enters tapped. / Whenever you cast a noncreature
    // spell, you may pay {B}. If you do, return this card from your
    // graveyard to your hand."
    NamedBehavior {
        name: "Shambling Cie'th",
        make: || Box::new(ShamblingCieth),
    },
    // "{X}{X}, {T}: Copy target activated or triggered ability you control
    // X times. You may choose new targets for the copies. This ability
    // can't be copied and X can't be 0."
    NamedBehavior {
        name: "Gogo, Master of Mimicry",
        make: || Box::new(GogoMasterOfMimicry),
    },
    // "Equipped creatures you control have haste. / Whenever a nontoken
    // Equipment you control enters, create a token that's a copy of it,
    // except it has 'This Equipment's equip abilities cost {2} less to
    // activate.' Sacrifice that token at the beginning of the next upkeep."
    NamedBehavior {
        name: "Firion, Wild Rose Warrior",
        make: || Box::new(FirionWildRoseWarrior),
    },
    // "Enchant creature / When this Aura enters, tap enchanted creature. /
    // Enchanted creature doesn't untap during its controller's untap step. /
    // When enchanted creature is dealt damage, sacrifice this Aura."
    NamedBehavior {
        name: "Sleep Magic",
        make: || Box::new(SleepMagic),
    },
    // "Flash / Enchant artifact or creature / When this Aura enters, tap
    // enchanted permanent. / Enchanted permanent doesn't untap during its
    // controller's untap step and its activated abilities can't be
    // activated."
    NamedBehavior {
        name: "Stuck in Summoner's Sanctum",
        make: || Box::new(StuckInSummonersSanctum),
    },
    // "Landfall — Whenever a land you control enters, put a +1/+1 counter on
    // target creature you control. / {5}{G}{G}: This enchantment becomes a
    // 7/7 Beast creature in addition to its other types."
    NamedBehavior {
        name: "Ride the Shoopuf",
        make: || Box::new(RideTheShoopuf),
    },
    // "If one or more tokens would be created under your control, those
    // tokens plus a 1/1 green Frog creature token are created instead. /
    // {2}, Sacrifice a Frog: Put a +1/+1 counter on Quina."
    NamedBehavior {
        name: "Quina, Qu Gourmet",
        make: || Box::new(QuinaQuGourmet),
    },
    // "Vigilance, ward {3} / Damage isn't removed from this creature during
    // cleanup steps. / All damage that would be dealt to you and other
    // permanents you control is dealt to this creature instead. / When this
    // creature dies, exile it and create ten tapped Treasure tokens."
    NamedBehavior {
        name: "Ancient Adamantoise",
        make: || Box::new(AncientAdamantoise),
    },
    // "First strike, trample, lifelink / Stagger — Whenever Lightning deals
    // combat damage to a player, until your next turn, if a source would
    // deal damage to that player or a permanent that player controls, it
    // deals double that damage instead."
    NamedBehavior {
        name: "Lightning, Army of One",
        make: || Box::new(LightningArmyOfOne),
    },
    // "Lands you control enter untapped. / The Minstrel's Ballad — At the
    // beginning of combat on your turn, if you control five or more Towns,
    // create a 2/2 Elemental creature token that's all colors. /
    // {3}{W}{U}{B}{R}{G}: Other creatures you control get +X/+X until end
    // of turn, where X is the number of Towns you control."
    NamedBehavior {
        name: "The Wandering Minstrel",
        make: || Box::new(TheWanderingMinstrel),
    },
    // "This spell can't be countered. / Flying / You have protection from
    // each of your opponents." (uncounterable and flying are data)
    NamedBehavior {
        name: "Absolute Virtue",
        make: || Box::new(AbsoluteVirtue),
    },
    // "Destroy all artifacts and creatures. End the turn."
    NamedBehavior {
        name: "Ultima",
        make: || Box::new(Ultima),
    },
    // "At the beginning of your end step, exile target creature you
    // control, then return it to the battlefield under its owner's control.
    // Then if it's the first end step of the turn, there is an additional
    // end step after this step."
    NamedBehavior {
        name: "Y'shtola Rhul",
        make: || Box::new(YshtolaRhul),
    },
    // "Equipped creature has double strike. / Whenever equipped creature
    // attacks, if it's the first combat phase of the turn, untap it. After
    // this phase, there is an additional combat phase. / Equip {3}"
    NamedBehavior {
        name: "Genji Glove",
        make: || {
            let mut e = Equipment::plain("{3}", (0, 0));
            e.grants = Keywords::DOUBLE_STRIKE;
            Box::new(GenjiGlove { inner: e })
        },
    },
    // "Reach / Vehicles you control get +1/+1 and have vigilance and reach. /
    // Whenever a Vehicle crewed by Balthier and Fran this turn attacks, if
    // it's the first combat phase of the turn, you may pay {1}{R}{G}. If
    // you do, after this phase, there is an additional combat phase."
    NamedBehavior {
        name: "Balthier and Fran",
        make: || Box::new(BalthierAndFran),
    },
    // "A Test of Your Reflexes! — When this Equipment enters, you may attach
    // it to target creature you control. If you do, that creature gains
    // first strike until end of turn and must be blocked this turn if able.
    // / Equipped creature gets +2/+1. / Equip {2}"
    NamedBehavior {
        name: "Magitek Scythe",
        make: || Box::new(MagitekScythe { inner: Equipment::plain("{2}", (2, 1)) }),
    },
    // "As long as equipped creature is attacking, it has first strike and
    // must be blocked if able. / Equipped creature has 'If a creature dying
    // causes a triggered ability of this creature or an emblem you own to
    // trigger, that ability triggers an additional time.' / Equip {2}"
    NamedBehavior {
        name: "The Masamune",
        make: || Box::new(TheMasamune { inner: Equipment::plain("{2}", (0, 0)) }),
    },
    // "Blue Magic — When Quistis Trepe enters, you may cast target instant
    // or sorcery card from a graveyard, and mana of any type can be spent
    // to cast that spell. If that spell would be put into a graveyard,
    // exile it instead."
    NamedBehavior {
        name: "Quistis Trepe",
        make: || Box::new(QuistisTrepe),
    },
    // "Whenever a creature you control attacks alone, it gains double
    // strike until end of turn. / Fire Cross — Whenever Seifer Almasy deals
    // combat damage to a player, you may cast target instant or sorcery
    // card with mana value 3 or less from your graveyard without paying its
    // mana cost. If that spell would be put into your graveyard, exile it
    // instead."
    NamedBehavior {
        name: "Seifer Almasy",
        make: || Box::new(SeiferAlmasy),
    },
    // "Whenever one or more Scouts, Pirates, and/or Rogues you control deal
    // combat damage to a player, exile the top card of that player's
    // library. You may cast it. If you don't, create a Treasure token. /
    // Whenever you cast a spell you don't own, put a +1/+1 counter on each
    // Scout, Pirate, and Rogue you control."
    NamedBehavior {
        name: "Vaan, Street Thief",
        make: || Box::new(VaanStreetThief),
    },
    // "Equipped creature gets +3/+2. / Whenever equipped creature deals
    // combat damage to a player, draw a card, then you may cast a spell
    // from your hand with mana value less than or equal to that damage
    // without paying its mana cost. / Equip {2}"
    NamedBehavior {
        name: "Buster Sword",
        make: || Box::new(BusterSword { inner: Equipment::plain("{2}", (3, 2)) }),
    },
    // "Menace / Whenever Reno and Rude deals combat damage to a player,
    // exile the top card of that player's library. Then you may sacrifice
    // another creature or artifact. If you do, you may play the exiled card
    // this turn, and mana of any type can be spent to cast it."
    NamedBehavior {
        name: "Reno and Rude",
        make: || Box::new(RenoAndRude),
    },
    // "At the beginning of your upkeep, each player exiles the top card of
    // their library. Until end of turn, you may play the card you own
    // exiled this way and each other card exiled this way with lesser mana
    // value than it without paying their mana costs." (the play window is
    // carried by the until-your-end-step exile mark)
    NamedBehavior {
        name: "Triple Triad",
        make: || Box::new(TripleTriad),
    },
    // "Hideaway 4 / {T}: Add {C}. / {2}, {T}: You may play the exiled card
    // without paying its mana cost if you control four or more legendary
    // creatures." (the {C} half is data)
    NamedBehavior {
        name: "Clive's Hideaway",
        make: || Box::new(ClivesHideaway),
    },
    // "Menace / Whenever Lightning deals combat damage to a player, exile
    // the top card of your library. You may play that card for as long as
    // you control Lightning."
    NamedBehavior {
        name: "Lightning, Security Sergeant",
        make: || Box::new(LightningSecuritySergeant),
    },
    // "Jump — During your turn, Kain has flying. / Whenever Kain deals
    // combat damage to a player, that player gains control of Kain. If they
    // do, you draw that many cards, create that many tapped Treasure
    // tokens, then lose that much life."
    NamedBehavior {
        name: "Kain, Traitorous Dragoon",
        make: || Box::new(KainTraitorousDragoon),
    },
    // "Jump — During your turn, Freya Crescent has flying. / {T}: Add {R}.
    // Spend this mana only to cast an Equipment spell or activate an equip
    // ability."
    NamedBehavior {
        name: "Freya Crescent",
        make: || Box::new(FreyaCrescent),
    },
    // "Flying, vigilance / {T}: Add {C}. Spend this mana only to cast an
    // artifact spell or activate an ability of an artifact source. / Crew 1"
    NamedBehavior {
        name: "Cargo Ship",
        make: || Box::new(CargoShip),
    },
    // "Other permanents you control have '{T}: Add one mana of any color.'"
    NamedBehavior {
        name: "A Realm Reborn",
        make: || Box::new(ARealmReborn),
    },
    // "Whenever you scry or surveil, draw a card."
    NamedBehavior {
        name: "Matoya, Archon Elder",
        make: || Box::new(MatoyaArchonElder),
    },
    // "Indestructible / When Zodiark enters, each player sacrifices half the
    // non-God creatures they control of their choice, rounded down. /
    // Whenever a player sacrifices another creature, put a +1/+1 counter on
    // Zodiark."
    NamedBehavior {
        name: "Zodiark, Umbral God",
        make: || Box::new(ZodiarkUmbralGod),
    },
    // "When Gaius van Baelsar enters, choose one — Each player sacrifices a
    // creature token of their choice; a nontoken creature of their choice;
    // an enchantment of their choice."
    NamedBehavior {
        name: "Gaius van Baelsar",
        make: || Box::new(GaiusVanBaelsar),
    },
    // "Search your library for a basic land card or Town card, put it onto
    // the battlefield tapped, then shuffle. When you search your library
    // this way, put a +1/+1 counter on target creature you control."
    NamedBehavior {
        name: "Prishe's Wanderings",
        make: || Box::new(PrishesWanderings),
    },
    // "When this creature enters, draw a card. / At the beginning of combat
    // on your turn, if you control an Equipment, you may pay {1}. When you
    // do, attach target Equipment you control to target creature you
    // control."
    NamedBehavior {
        name: "Weapons Vendor",
        make: || Box::new(WeaponsVendor),
    },
    // "When this artifact enters, exile target nonland permanent an opponent
    // controls until this artifact leaves the battlefield. / {T}: Add {W}."
    NamedBehavior {
        name: "White Auracite",
        make: || Box::new(WhiteAuracite),
    },
    // "This creature can't be blocked except by three or more creatures. /
    // {8}: Return this card from your graveyard to the battlefield tapped
    // with a finality counter on it."
    NamedBehavior {
        name: "Relentless X-ATM092",
        make: || Box::new(RelentlessXAtm092),
    },
    // "This land enters tapped. As it enters, choose a color. / {T}: Add one
    // mana of the chosen color."
    NamedBehavior {
        name: "Crossroads Village",
        make: || Box::new(CrossroadsVillage),
    },
    // "When this creature enters, choose one — Destroy target creature that
    // was dealt damage this turn.; Exile up to two target cards from a
    // single graveyard."
    NamedBehavior {
        name: "Qutrub Forayer",
        make: || Box::new(QutrubForayer),
    },
    // "During your turn, as long as Cloud is equipped, it has double strike
    // and indestructible. / Equip abilities you activate that target Cloud
    // cost {2} less to activate."
    NamedBehavior {
        name: "Cloud, Planet's Champion",
        make: || Box::new(CloudPlanetsChampion),
    },
    // "Whenever you cast your first Human creature spell each turn, that
    // creature enters with an additional +1/+1 counter on it for each Dog
    // and/or Wolf you control. / {T}: Add one mana of any color."
    NamedBehavior {
        name: "Torgal, A Fine Hound",
        make: || Box::new(TorgalAFineHound),
    },
    // "At the beginning of combat on your turn, put a number of +1/+1
    // counters equal to Jenova's power on up to one other target creature.
    // That creature becomes a Mutant in addition to its other types. /
    // Whenever a Mutant you control dies during your turn, you draw cards
    // equal to its power."
    NamedBehavior {
        name: "Jenova, Ancient Calamity",
        make: || Box::new(JenovaAncientCalamity),
    },
    // "Job select / Equipped creature is a Wizard in addition to its other
    // types and has 'Whenever you cast a noncreature spell and whenever you
    // draw your third card each turn, put a +1/+1 counter on this
    // creature.' / Diana — Equip {2}"
    NamedBehavior {
        name: "Astrologian's Planisphere",
        make: || Box::new(AstrologiansPlanisphere),
    },
    // "Flying / {T}: You may put a land card from your hand onto the
    // battlefield. / {3}: Until end of turn, this creature's base power
    // becomes equal to the number of Towns you control."
    NamedBehavior {
        name: "PuPu UFO",
        make: || Box::new(PupuUfo),
    },
    // "Zack Fair enters with a +1/+1 counter on it. / {1}, Sacrifice Zack
    // Fair: Target creature you control gains indestructible until end of
    // turn. Put Zack Fair's counters on that creature and attach an
    // Equipment that was attached to Zack Fair to that creature."
    NamedBehavior {
        name: "Zack Fair",
        make: || Box::new(ZackFair),
    },
    // "Until end of turn, target creature gets +1/+0 and gains 'When this
    // creature dies, put a number of +1/+1 counters equal to its power on
    // up to one target creature.'"
    NamedBehavior {
        name: "Galuf's Final Act",
        make: || Box::new(GalufsFinalAct),
    },
    // "{T}: Add {C}. / {5}, {T}: Mill two cards. Then you may sacrifice
    // this land. When you do, return another target permanent card from
    // your graveyard to your hand."
    NamedBehavior {
        name: "Eden, Seat of the Sanctum",
        make: || Box::new(EdenSeatOfTheSanctum),
    },
    // "Landfall — Whenever a land you control enters, you may discard a
    // card. If you do, draw a card. / Summon — {X}, {T}: Return target Saga
    // card with mana value X from your graveyard to the battlefield with a
    // finality counter on it. It gains haste until end of turn. Activate
    // only as a sorcery."
    NamedBehavior {
        name: "Rydia, Summoner of Mist",
        make: || Box::new(RydiaSummonerOfMist),
    },
    // "Choose one or more — Target creature you control fights target
    // creature an opponent controls.; Remove a lore counter from target
    // Saga you control.; Put a lore counter on target Saga you control."
    NamedBehavior {
        name: "Clash of the Eikons",
        make: || Box::new(ClashOfTheEikons),
    },
    // "Whenever one or more cards leave your graveyard, you draw a card and
    // you lose 1 life. This ability triggers only once each turn."
    NamedBehavior {
        name: "Fang, Fearless l'Cie",
        make: || Box::new(FangFearlessLCie),
    },
    // "At the beginning of combat on your turn, target creature you control
    // gets +2/+0 until end of turn. / At the end of combat on your turn, if
    // a player was dealt 6 or more combat damage this turn, transform this
    // enchantment, then attach it to a creature you control."
    NamedBehavior {
        name: "Sidequest: Play Blitzball",
        make: || Box::new(SidequestPlayBlitzball),
    },
    // "Double Overdrive — Equipped creature gets +2/+0 and has double
    // strike. / Equip {3}"
    NamedBehavior {
        name: "World Champion, Celestial Weapon",
        make: || Box::new(WorldChampionCelestialWeapon),
    },
    // "When this enchantment enters, create a 2/2 green Bird creature token
    // ... / At the beginning of your first main phase, if you control four
    // or more Birds, transform this enchantment."
    NamedBehavior {
        name: "Sidequest: Raise a Chocobo",
        make: || Box::new(SidequestRaiseAChocobo),
    },
    // "When this permanent transforms into Black Chocobo, search your
    // library for a land card, put it onto the battlefield tapped, then
    // shuffle. / Landfall — Whenever a land you control enters, Birds you
    // control get +1/+0 until end of turn."
    NamedBehavior {
        name: "Black Chocobo",
        make: || Box::new(BlackChocobo),
    },
    // "At the beginning of your upkeep, look at the top card of your
    // library. If it's an artifact or creature card, you may reveal it and
    // put it into your hand. If you put a card into your hand this way,
    // create a Food token and transform this enchantment."
    NamedBehavior {
        name: "Sidequest: Catch a Fish",
        make: || Box::new(SidequestCatchAFish),
    },
    // "{T}: Add {W}. / {3}, {T}, Sacrifice an artifact: Put a +1/+1 counter
    // on each creature you control. Activate only as a sorcery."
    NamedBehavior {
        name: "Cooking Campsite",
        make: || Box::new(CookingCampsite),
    },
    // "When this enchantment enters, destroy up to one target creature. /
    // At the beginning of your end step, if a creature died under an
    // opponent's control this turn, create a Treasure token. Then if you
    // control three or more Treasures, transform this enchantment."
    NamedBehavior {
        name: "Sidequest: Hunt the Mark",
        make: || Box::new(SidequestHuntTheMark),
    },
    // "{1}{B}, Sacrifice another creature or artifact: Yiazmat gains
    // indestructible until end of turn. Tap it."
    NamedBehavior {
        name: "Yiazmat, Ultimate Mark",
        make: || Box::new(YiazmatUltimateMark),
    },
    // "Whenever a creature an opponent controls dies, put a number of +1/+1
    // counters on Vincent Valentine equal to that creature's power. /
    // Whenever Vincent Valentine attacks, you may transform it."
    NamedBehavior {
        name: "Vincent Valentine",
        make: || Box::new(VincentValentine),
    },
    // "Trample, lifelink / When Galian Beast dies, return it to the
    // battlefield tapped (front face up)." One struct serves both faces:
    // the corpse reverts to Vincent, and the died-as stamp tells the story.
    NamedBehavior {
        name: "Galian Beast",
        make: || Box::new(VincentValentine),
    },
    // "My First Friend — When Zenos enters, choose a creature an opponent
    // controls. Until end of turn, creatures other than Zenos and the
    // chosen creature get -2/-2. / When the chosen creature leaves the
    // battlefield, transform Zenos yae Galvus."
    NamedBehavior {
        name: "Zenos yae Galvus",
        make: || Box::new(ZenosYaeGalvus),
    },
    // "Flying / As this creature transforms into Shinryu, choose an
    // opponent. / Burning Chains — When the chosen player loses the game,
    // you win the game." Both lines are no-ops with exactly two players:
    // the only opponent losing already ends the game in your favor.
    NamedBehavior {
        name: "Shinryu, Transcendent Rival",
        make: || Box::new(ShinryuTranscendentRival),
    },
    // "The first legendary creature spell you cast each turn costs {2} less
    // to cast. / At the beginning of combat on your turn, if you control
    // two or more other legendary creatures, you may transform Serah."
    NamedBehavior {
        name: "Serah Farron",
        make: || Box::new(SerahFarron),
    },
    // "The first legendary creature spell you cast each turn costs {2} less
    // to cast. / Legendary creatures you control get +2/+2."
    NamedBehavior {
        name: "Crystallized Serah",
        make: || Box::new(CrystallizedSerah),
    },
    // "Menace / Whenever Jecht deals combat damage to a player, you may
    // exile it, then return it to the battlefield transformed under its
    // owner's control."
    NamedBehavior {
        name: "Jecht, Reluctant Guardian",
        make: || Box::new(JechtReluctantGuardian),
    },
    // "I, II — Jecht Beam — Each opponent discards a card and you draw a
    // card. / III — Ultimate Jecht Shot — Each opponent sacrifices two
    // creatures of their choice."
    NamedBehavior {
        name: "Braska's Final Aeon",
        make: || Box::new(BraskasFinalAeon),
    },
    // "Dragonfire Dive — During your turn, Dion and other Knights you
    // control have flying. / When Dion enters, create a 2/2 white Knight
    // creature token. / {4}{W}{W}, {T}: Exile Dion, then return it
    // transformed. Activate only as a sorcery."
    NamedBehavior {
        name: "Dion, Bahamut's Dominant",
        make: || Box::new(DionBahamutsDominant),
    },
    // "I, II — Wings of Light — +1/+1 counter on each other creature you
    // control; they gain flying. / III — Gigaflare — Destroy target
    // permanent. Exile Bahamut, then return it front face up."
    NamedBehavior {
        name: "Bahamut, Warden of Light",
        make: || Box::new(BahamutWardenOfLight),
    },
    // "When Jill enters, return up to one other target nonland permanent
    // to its owner's hand. / {3}{U}{U}, {T}: Exile Jill, then return it
    // transformed. Activate only as a sorcery."
    NamedBehavior {
        name: "Jill, Shiva's Dominant",
        make: || Box::new(JillShivasDominant),
    },
    // "I, II — Mesmerize — Target creature can't be blocked this turn. /
    // III — Cold Snap — Tap all lands your opponents control. Exile Shiva,
    // then return it front face up."
    NamedBehavior {
        name: "Shiva, Warden of Ice",
        make: || Box::new(ShivaWardenOfIce),
    },
    // "When Clive enters, you may discard your hand, then draw cards equal
    // to your devotion to red. / {4}{R}{R}, {T}: Exile Clive, then return
    // it transformed. Activate only as a sorcery."
    NamedBehavior {
        name: "Clive, Ifrit's Dominant",
        make: || Box::new(CliveIfritsDominant),
    },
    // "I — Lunge — Ifrit fights up to one other target creature. / II, III
    // — Brimstone — Add {R}{R}{R}{R}. If Ifrit has three or more lore
    // counters on it, exile it, then return it front face up."
    NamedBehavior {
        name: "Ifrit, Warden of Inferno",
        make: || Box::new(IfritWardenOfInferno),
    },
    // "When Joshua enters, discard up to two cards, then draw that many. /
    // {3}{R}{W}, {T}: Exile Joshua, then return it transformed. Activate
    // only as a sorcery."
    NamedBehavior {
        name: "Joshua, Phoenix's Dominant",
        make: || Box::new(JoshuaPhoenixsDominant),
    },
    // "I, II — Rising Flames — Phoenix deals 2 damage to each opponent. /
    // III — Flames of Rebirth — Return any number of target creature cards
    // with total mana value 6 or less from your graveyard to the
    // battlefield. Exile Phoenix, then return it front face up."
    NamedBehavior {
        name: "Phoenix, Warden of Fire",
        make: || Box::new(PhoenixWardenOfFire),
    },
    // "At the beginning of your end step, create a tapped 0/1 black Wizard
    // creature token ... Then if you control four or more Wizards,
    // transform Kuja."
    NamedBehavior {
        name: "Kuja, Genome Sorcerer",
        make: || Box::new(KujaGenomeSorcerer),
    },
    // "Flare Star — If a Wizard you control would deal damage to a
    // permanent or player, it deals double that damage instead."
    NamedBehavior {
        name: "Trance Kuja, Fate Defied",
        make: || Box::new(TranceKujaFateDefied),
    },
    // "Whenever Kefka enters or attacks, each player discards a card. Then
    // you draw a card for each card type among cards discarded this way. /
    // {8}: Each opponent sacrifices a permanent of their choice. Transform
    // Kefka. Activate only as a sorcery."
    NamedBehavior {
        name: "Kefka, Court Mage",
        make: || Box::new(KefkaCourtMage),
    },
    // "Whenever an opponent loses life during your turn, you draw that many
    // cards."
    NamedBehavior {
        name: "Kefka, Ruler of Ruin",
        make: || Box::new(KefkaRulerOfRuin),
    },
    // "Whenever Sephiroth enters or attacks, you may sacrifice another
    // creature. If you do, draw a card. / Whenever another creature dies,
    // target opponent loses 1 life and you gain 1 life. If this is the
    // fourth time this ability has resolved this turn, transform."
    NamedBehavior {
        name: "Sephiroth, Fabled SOLDIER",
        make: || Box::new(SephirothFabledSoldier),
    },
    // "Super Nova — As this transforms, you get an emblem with 'Whenever a
    // creature dies, target opponent loses 1 life and you gain 1 life.' /
    // Whenever Sephiroth attacks, you may sacrifice any number of other
    // creatures. If you do, draw that many cards."
    NamedBehavior {
        name: "Sephiroth, One-Winged Angel",
        make: || Box::new(SephirothFabledSoldier),
    },
    // "Whenever you cast a noncreature spell, surveil 1. / {3}{B}{B}{R}{R}:
    // Return this card from your graveyard to the battlefield transformed.
    // Activate only as a sorcery."
    NamedBehavior {
        name: "Garland, Knight of Cornelia",
        make: || Box::new(GarlandKnightOfCornelia),
    },
    // "Flying / When Chaos dies, put it on the bottom of its owner's
    // library."
    NamedBehavior {
        name: "Chaos, the Endless",
        make: || Box::new(GarlandKnightOfCornelia),
    },
    // "When Terra enters, mill five cards. Put up to one enchantment card
    // milled this way into your hand. / Trance — {4}{R}{G}, {T}: Exile
    // Terra, then return it transformed. Activate only as a sorcery."
    NamedBehavior {
        name: "Terra, Magical Adept",
        make: || Box::new(TerraMagicalAdept),
    },
    // "I, II, III — Create a token copy of target nonlegendary enchantment
    // you control; haste; up to three lore counters if a Saga; sacrifice it
    // at the beginning of your next end step. / IV — Add two of each color.
    // Exile Esper Terra, then return it front face up."
    NamedBehavior {
        name: "Esper Terra",
        make: || Box::new(EsperTerra),
    },
    // "Tiered. Until end of turn, target creature you control gains 'When
    // this creature dies, return it to the battlefield tapped' and has the
    // chosen base power and toughness: Galian Beast {0} 3/2, Death Gigas
    // {1} 5/2, Hellmasker {3} 7/2."
    NamedBehavior {
        name: "Vincent's Limit Break",
        make: || Box::new(VincentsLimitBreak),
    },
    // "I — Return each creature that isn't a Kraken, Leviathan, Merfolk,
    // Octopus, or Serpent to its owner's hand. / II, III — Until end of
    // turn, whenever one of those attacks, draw a card. / Ward {2}"
    NamedBehavior {
        name: "Summon: Leviathan",
        make: || Box::new(SummonLeviathan),
    },
    // "{T}: Add {U} or {R}. Spend this mana only to cast a noncreature
    // spell. / Big noncreature casts stack counters; at three, hell."
    NamedBehavior {
        name: "The Emperor of Palamecia",
        make: || Box::new(TheEmperorOfPalamecia),
    },
    // "Starfall — Whenever The Lord Master of Hell attacks, it deals X
    // damage to each opponent, where X is the number of noncreature,
    // nonland cards in your graveyard."
    NamedBehavior {
        name: "The Lord Master of Hell",
        make: || Box::new(TheEmperorOfPalamecia),
    },
    // "Whenever you cast a legendary spell, draw a card. Only once each
    // turn. / Hero's Sundering — {7}, {T}: Exile target nonland permanent.
    // Transform Venat. Activate only as a sorcery."
    NamedBehavior {
        name: "Venat, Heart of Hydaelyn",
        make: || Box::new(VenatHeartOfHydaelyn),
    },
    // "Blessing of Light — At the beginning of combat on your turn, put a
    // +1/+1 counter on another target creature you control. Until your
    // next turn, it gains indestructible. If it is legendary, draw a card."
    NamedBehavior {
        name: "Hydaelyn, the Mothercrystal",
        make: || Box::new(VenatHeartOfHydaelyn),
    },
    // "Whenever Ultimecia enters or attacks, surveil 2. / At the beginning
    // of your end step, you may pay {4}{U}{U}{B}{B} and exile eight cards
    // from your graveyard. If you do, transform Ultimecia."
    NamedBehavior {
        name: "Ultimecia, Time Sorceress",
        make: || Box::new(UltimeciaTimeSorceress),
    },
    // "Menace / Time Compression — When this creature transforms into
    // Ultimecia, Omnipotent, take an extra turn after this one."
    NamedBehavior {
        name: "Ultimecia, Omnipotent",
        make: || Box::new(UltimeciaTimeSorceress),
    },
    // Adventure faces of the five split Towns (CR 715).
    NamedBehavior {
        name: "Mage Siege",
        make: || Box::new(MageSiege),
    },
    NamedBehavior {
        name: "Reactor Raid",
        make: || Box::new(ReactorRaid),
    },
    NamedBehavior {
        name: "Faith & Grief",
        make: || Box::new(FaithAndGrief),
    },
    NamedBehavior {
        name: "Lasting Fayth",
        make: || Box::new(LastingFayth),
    },
    NamedBehavior {
        name: "Overture",
        make: || Box::new(Overture),
    },
    // "Surveil 2. You gain 2 life. If this spell was cast from a graveyard,
    // exile it, then put it onto the battlefield transformed with a
    // finality counter on it. / Flashback {3}{G}"
    NamedBehavior {
        name: "Esper Origins",
        make: || Box::new(EsperOrigins),
    },
    // "I — Reveal the top card of your library; a permanent card goes to
    // hand. / II — Add {G}{G}. / III — Other creatures you control get
    // +2/+2 and gain trample until end of turn."
    NamedBehavior {
        name: "Summon: Esper Maduin",
        make: || Box::new(SummonEsperMaduin),
    },
    // "Equipped creature gets +1/+1. / {5}{W}{W}: Exile this Equipment,
    // then return it to the battlefield transformed. Activate only as a
    // sorcery. / Equip {1}"
    NamedBehavior {
        name: "Crystal Fragments",
        make: || Box::new(CrystalFragments),
    },
    // "I, II — Prevent all damage that would be dealt to creatures you
    // control this turn. / III — Tap all creatures your opponents control."
    NamedBehavior {
        name: "Summon: Alexander",
        make: || Box::new(SummonAlexander),
    },
    // "Whenever Ultima attacks, put a blight counter on target land ... /
    // Whenever you tap a land for {C}, add an additional {C}."
    NamedBehavior {
        name: "Ultima, Origin of Oblivion",
        make: || Box::new(UltimaOriginOfOblivion),
    },
];

/// "artifact, enchantment, or creature with flying" — Airship Crash.
fn airship_crash_target(g: &Game, o: ObjId) -> bool {
    let ty = g.card(o).types;
    ty.has(TypeSet::ARTIFACT)
        || ty.has(TypeSet::ENCHANTMENT)
        || (ty.has(TypeSet::CREATURE)
            && mtg_core::rules::derived_keywords(g, o).has(Keywords::FLYING))
}

/// Attach behaviors to their cards and mark them verified.
///
/// Verification here is the human sign-off the `verified` flag documents: each
/// entry in [`BEHAVIORS`] has a test pinning it to oracle text.
fn attach_behaviors(db: &mut CardDb, ids: &[BehaviorId]) {
    for (entry, id) in BEHAVIORS.iter().zip(ids) {
        match db.find_by_name(entry.name) {
            Some(card_id) => {
                let card = db.get_mut(card_id);
                card.behavior = *id;
                card.verified = true;
            }
            None => debug_assert!(
                false,
                "behavior registered for '{}' but no such card in the set",
                entry.name
            ),
        }
    }
}

/// Generic "when <trigger>, run these effects" behavior.
///
/// Covers the whole tier of ETB/dies/attacks cards whose effect is expressible
/// in the [`Effect`] vocabulary. One struct rather than one per card: the
/// entries in [`BEHAVIORS`] read like the oracle text they implement.
struct Triggered {
    kind: TriggerKind,
    effects: Vec<Effect>,
    /// Targets the trigger declares as it goes on the stack.
    targets: Vec<TargetRequirement>,
}

impl Triggered {
    fn on(kind: TriggerKind, effects: Vec<Effect>) -> Box<Self> {
        Box::new(Triggered { kind, effects, targets: Vec::new() })
    }
}

impl CardBehavior for Triggered {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == self.kind
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == self.kind {
            self.targets.clone()
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == self.kind {
            for e in &self.effects {
                apply_effect(g, ctx, e);
            }
        }
    }
}

/// A scripted spell with per-target refinements the `TargetKind` grid cannot
/// express ("target creature card", "artifact, creature, or land").
struct FilteredScript {
    script: SpellScript,
    filters: Vec<Option<fn(&Game, ObjId) -> bool>>,
}

impl CardBehavior for FilteredScript {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        self.script.targets.clone()
    }
    fn target_legal(&self, g: &Game, _source: ObjId, idx: usize, t: Target) -> bool {
        match (self.filters.get(idx).copied().flatten(), t) {
            (Some(f), Target::Object(o)) => f(g, o),
            _ => true,
        }
    }
    fn script(&self) -> Option<&SpellScript> {
        Some(&self.script)
    }
}

fn is_creature_card(g: &Game, o: ObjId) -> bool {
    g.card(o).types.has(TypeSet::CREATURE)
}

fn count_equipment(g: &Game, p: PlayerId) -> usize {
    count_of(g, p, |g, o| {
        g.card(o).subtypes.iter().any(|s| g.db.subtype_name(*s) == "Equipment")
    })
}

/// Moogles' Valor: token per creature you control, then mass indestructible.
struct MooglesValor;

impl CardBehavior for MooglesValor {
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let n = count_of(g, ctx.controller, |g, o| g.card(o).types.has(TypeSet::CREATURE));
        apply_effect(
            g,
            ctx,
            &Effect::CreateToken { card_name: "Moogle", count: n as u32, who: Scope::You },
        );
        // "Then": the new Moogles are creatures you control by the time the
        // second sentence applies, so they are indestructible too.
        apply_effect(
            g,
            ctx,
            &Effect::GrantKeywordsUntilEndOfTurn {
                keywords: Keywords::INDESTRUCTIBLE,
                what: Scope::CreaturesYouControl,
            },
        );
    }
}

/// Slash of Light: damage = your creatures + your Equipment.
struct SlashOfLight;

impl CardBehavior for SlashOfLight {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let amount = count_of(g, ctx.controller, |g, o| g.card(o).types.has(TypeSet::CREATURE))
            + count_equipment(g, ctx.controller);
        apply_effect(
            g,
            ctx,
            &Effect::DealDamage { amount: amount as i32, to: Scope::Target(0) },
        );
    }
}

/// Judgment Bolt: 5 to the creature, Equipment-count to its controller.
struct JudgmentBolt;

impl CardBehavior for JudgmentBolt {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(victim) = ctx.target(0).object() else { return };
        if !g.on_battlefield(victim) {
            return; // target left; the whole spell fizzles (CR 608.2b)
        }
        let controller = g.controller(victim);
        let x = count_equipment(g, ctx.controller) as i32;
        apply_effect(g, ctx, &Effect::DealDamage { amount: 5, to: Scope::Target(0) });
        mtg_core::rules::lose_life(g, controller, x);
    }
}

/// Evil Reawakened: graveyard creature to the battlefield with two counters.
struct EvilReawakened;

impl CardBehavior for EvilReawakened {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours()]
    }
    fn target_legal(&self, g: &Game, _source: ObjId, _idx: usize, t: Target) -> bool {
        t.object().map_or(true, |o| is_creature_card(g, o))
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(o) = ctx.target(0).object() else { return };
        if g.zone_of(o) != mtg_core::ids::ZoneKind::Graveyard {
            return; // moved before resolution; fizzle
        }
        let owner = g.objects.owner[o.idx()];
        mtg_core::rules::leave_graveyard(
            g,
            o,
            mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, owner),
        );
        g.set_controller(o, ctx.controller);
        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        if g.card(o).enters_tapped {
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
        }
        let ts = g.next_timestamp();
        g.set_obj_timestamp(o, ts);
        mtg_core::rules::put_plus_counters(g, o, 2);
        mtg_core::rules::on_permanent_entered(g, o);
    }
}

/// Relm's Sketching: token copy of an artifact, creature or land.
struct RelmsSketching;

impl CardBehavior for RelmsSketching {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Permanent)]
    }
    fn target_legal(&self, g: &Game, _source: ObjId, _idx: usize, t: Target) -> bool {
        t.object().map_or(true, |o| {
            let ty = g.card(o).types;
            ty.has(TypeSet::ARTIFACT) || ty.has(TypeSet::CREATURE) || ty.has(TypeSet::LAND)
        })
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(original) = ctx.target(0).object() else { return };
        if !g.on_battlefield(original) {
            return;
        }
        // A token copy copies the printed card, not the object's current state
        // (CR 707.2): same CardId, fresh object.
        let card = g.objects.card[original.idx()];
        let t = g.create_object(
            card,
            ctx.controller,
            mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, ctx.controller),
            true,
        );
        g.add_flag(t, mtg_core::state::ObjFlags::SUMMONING_SICK);
        if g.card(t).enters_tapped {
            g.add_flag(t, mtg_core::state::ObjFlags::TAPPED);
        }
        mtg_core::rules::on_permanent_entered(g, t);
    }
}

/// Jumbo Cactuar: attack trigger, +9999/+0 to itself until end of turn.
struct TenThousandNeedles;

impl CardBehavior for TenThousandNeedles {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        // "it gets" refers to the creature that attacked; if it has left the
        // battlefield by the time the trigger resolves, the pump fizzles.
        if kind == TriggerKind::Attacks && g.on_battlefield(source) {
            g.pump_until_eot(source, 9999, 0);
        }
    }
}

/// Adventurer's Inn: ETB life gain. The {T}: Add {C} half is plain data.
struct AdventurersInn;

impl CardBehavior for AdventurersInn {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            mtg_core::rules::gain_life(g, ctx.controller, 2);
        }
    }
}

/// Conditional or counting static buffs a card applies to itself.
///
/// One impl rather than one struct per card because the shape is identical:
/// `static_pt_bonus` fires only when `other` is the card itself, and the
/// variants differ only in what they count.
enum SelfBuffKind {
    /// "As long as you control seven or more lands, this gets +P/+T."
    Lands7 { power: i16, toughness: i16 },
    /// "As long as you control two or more artifacts, this gets +P/+T."
    Artifacts2 { power: i16, toughness: i16 },
    /// "This card's power is equal to the number of creatures you control."
    /// Sound only while the base power imports as 0.
    PowerPerYourCreature,
    /// "+1/+1 for each Equipment you control."
    PerYourEquipment,
    /// "+1/+1 for each noncreature, nonland card in your graveyard."
    PerGraveNoncreatureNonland,
    /// "Power is equal to the number of permanent cards in your graveyard."
    PowerPerGravePermanent,
}

struct SelfBuff(SelfBuffKind);

impl CardBehavior for SelfBuff {
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if other != self_obj || !g.on_battlefield(self_obj) {
            return (0, 0);
        }
        let you = g.controller(self_obj);
        match self.0 {
            SelfBuffKind::Lands7 { power, toughness } => {
                if count_of(g, you, |g, o| g.card(o).types.has(TypeSet::LAND)) >= 7 {
                    (power, toughness)
                } else {
                    (0, 0)
                }
            }
            SelfBuffKind::Artifacts2 { power, toughness } => {
                if count_of(g, you, |g, o| g.card(o).types.has(TypeSet::ARTIFACT)) >= 2 {
                    (power, toughness)
                } else {
                    (0, 0)
                }
            }
            SelfBuffKind::PowerPerYourCreature => {
                (count_of(g, you, |g, o| g.card(o).types.has(TypeSet::CREATURE)) as i16, 0)
            }
            SelfBuffKind::PerYourEquipment => {
                let n = count_of(g, you, |g, o| {
                    g.card(o)
                        .subtypes
                        .iter()
                        .any(|s| g.db.subtype_name(*s) == "Equipment")
                }) as i16;
                (n, n)
            }
            SelfBuffKind::PerGraveNoncreatureNonland => {
                let n = g
                    .zone(mtg_core::ids::ZoneKind::Graveyard, you)
                    .iter()
                    .filter(|o| {
                        let ty = g.card(**o).types;
                        !ty.has(TypeSet::CREATURE) && !ty.has(TypeSet::LAND)
                    })
                    .count() as i16;
                (n, n)
            }
            SelfBuffKind::PowerPerGravePermanent => {
                let n = g
                    .zone(mtg_core::ids::ZoneKind::Graveyard, you)
                    .iter()
                    .filter(|o| g.card(**o).types.is_permanent())
                    .count() as i16;
                (n, 0)
            }
        }
    }
}

/// The Crystal's Chosen: four Heroes, then a counter on everything.
struct CrystalsChosen;

impl CardBehavior for CrystalsChosen {
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Hero", count: 4, who: Scope::You });
        apply_effect(g, ctx, &Effect::PutPlusCounters { count: 1, what: Scope::CreaturesYouControl });
    }
}

/// Tifa: landfall doubles her power for the turn.
struct TifaLockhart;

impl CardBehavior for TifaLockhart {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourLandEnters
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        if kind == TriggerKind::YourLandEnters && g.on_battlefield(source) {
            let (p, _) = mtg_core::rules::derived_pt(g, source);
            g.pump_until_eot(source, p, 0);
        }
    }
}

/// Prompto: big casts pay out in Treasure.
struct Prompto;

impl CardBehavior for Prompto {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CastNoncreature && ctx.x >= 4 {
            apply_effect(g, ctx, &Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You });
        }
    }
}

/// You're Not Alone: bigger with a board.
struct YoureNotAlone;

impl CardBehavior for YoureNotAlone {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let creatures = count_of(g, ctx.controller, |g, o| g.card(o).types.has(TypeSet::CREATURE));
        let n = if creatures >= 3 { 4 } else { 2 };
        apply_effect(g, ctx, &Effect::PumpUntilEndOfTurn { power: n, toughness: n, what: Scope::Target(0) });
    }
}

/// Barret: attack damage scaled by equipped creatures.
struct BarretWallace;

impl CardBehavior for BarretWallace {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Attacks {
            return;
        }
        let equipped = count_of(g, ctx.controller, |g, o| {
            g.card(o).types.has(TypeSet::CREATURE)
                && g.battlefield().iter().any(|&e| {
                    g.objects.attached_to[e.idx()] == o && has_subtype(g, e, "Equipment")
                })
        });
        if equipped > 0 {
            // The defending player is the non-active player in a two-player
            // game; Barret attacks on his controller's turn.
            mtg_core::rules::lose_life(g, ctx.controller.opponent(), equipped as i32);
        }
    }
}

/// Instant Ramen: comfort food. Flash is data; the rest is here.
struct InstantRamen;

impl CardBehavior for InstantRamen {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}")
            .tap()
            .sac_self()
            .effect(Effect::GainLife { amount: 3, to: Scope::You })]
    }
}

/// Cactuar: scurries home unless it just arrived. "Didn't enter this turn" is
/// exactly the summoning-sickness flag on the controller's own end step.
struct Cactuar;

impl CardBehavior for Cactuar {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EndStep
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EndStep || g.active != ctx.controller {
            return;
        }
        if g.on_battlefield(source) && !g.has_flag(source, mtg_core::state::ObjFlags::SUMMONING_SICK) {
            let owner = g.objects.owner[source.idx()];
            g.move_to_zone(
                source,
                mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Hand, owner),
            );
        }
    }
}

/// Exdeath, Void Warlock: ETB life, end-step transform check.
struct Exdeath;

impl CardBehavior for Exdeath {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::EndStep)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                mtg_core::rules::gain_life(g, ctx.controller, 3);
            }
            TriggerKind::EndStep => {
                // "your end step" — the trigger is offered on every end step;
                // the condition selects the controller's own.
                if g.active != ctx.controller || !g.on_battlefield(source) {
                    return;
                }
                let grave_permanents = g
                    .zone(mtg_core::ids::ZoneKind::Graveyard, ctx.controller)
                    .iter()
                    .filter(|o| g.card(**o).types.is_permanent())
                    .count();
                if grave_permanents >= 6 {
                    mtg_core::rules::transform(g, source);
                }
            }
            _ => {}
        }
    }
}

/// Dark Confidant: upkeep card at a price. The reveal carries no choice, so
/// the whole trigger is deterministic.
struct DarkConfidant;

impl CardBehavior for DarkConfidant {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Upkeep
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Upkeep || g.active != ctx.controller {
            return;
        }
        let Some(&top) = g.library(ctx.controller).last() else {
            return;
        };
        let mv = g.card(top).mana_cost.mana_value() as i32;
        mtg_core::rules::draw_card(g, ctx.controller);
        mtg_core::rules::lose_life(g, ctx.controller, mv);
    }
}

/// Cloud of Darkness: ETB, opponent's creature gets -X/-X, X = permanent cards
/// in your graveyard.
struct ParticleBeam;

impl CardBehavior for ParticleBeam {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        let x = g
            .zone(mtg_core::ids::ZoneKind::Graveyard, ctx.controller)
            .iter()
            .filter(|o| g.card(**o).types.is_permanent())
            .count() as i16;
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                g.pump_until_eot(o, -x, -x);
                mtg_core::rules::state_based_actions(g);
            }
        }
    }
}

/// Rufus Shinra: attack trigger, create Darkstar unless one is already yours.
struct RufusShinra;

impl CardBehavior for RufusShinra {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Attacks {
            return;
        }
        // The intervening "if" clause is checked on resolution as well as on
        // trigger (CR 603.4).
        let already = count_of(g, ctx.controller, |g, o| {
            g.card(o).name == "Darkstar" && g.card(o).types.has(TypeSet::CREATURE)
        });
        if already == 0 {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Darkstar", count: 1, who: Scope::You },
            );
        }
    }
}

fn count_of(g: &Game, p: PlayerId, pred: impl Fn(&Game, ObjId) -> bool) -> usize {
    g.permanents_of(p).filter(|o| pred(g, *o)).count()
}

fn is_creature_or_artifact(g: &Game, o: ObjId) -> bool {
    let ty = g.card(o).types;
    ty.has(TypeSet::CREATURE) || ty.has(TypeSet::ARTIFACT)
}

/// Coeurl: "{1}{W}, {T}: Tap target nonenchantment creature."
struct Coeurl;

impl CardBehavior for Coeurl {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{1}{W}")
            .tap()
            .target_filtered(TargetRequirement::new(TargetKind::Creature), |g, _src, o| {
                !g.card(o).types.has(TypeSet::ENCHANTMENT)
            })
            .effect(Effect::Tap { what: Scope::Target(0) })]
    }
}

/// Gran Pulse Ochu: "{8}: +1/+1 per permanent card in your graveyard, EOT."
struct GranPulseOchu;

impl CardBehavior for GranPulseOchu {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{8}")]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        if index != 0 || !g.on_battlefield(source) {
            return;
        }
        let n = g
            .zone(mtg_core::ids::ZoneKind::Graveyard, ctx.controller)
            .iter()
            .filter(|o| g.card(**o).types.is_permanent())
            .count() as i16;
        g.pump_until_eot(source, n, n);
    }
}

/// Ahriman: "{3}, Sacrifice another creature or artifact: Draw a card."
struct Ahriman;

impl CardBehavior for Ahriman {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{3}")
            .sac_other(is_creature_or_artifact)
            .effect(Effect::DrawCards { count: 1, who: Scope::You })]
    }
}

/// Blazing Bomb: cast-watch counter plus the Blow Up sacrifice ability.
struct BlazingBomb;

impl CardBehavior for BlazingBomb {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CastNoncreature && ctx.x >= 4 && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("")
            .tap()
            .sac_self()
            .sorcery()
            .target(TargetRequirement::new(TargetKind::Creature))]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        // Last-known information (CR 608.2h): the activation snapshotted the
        // bomb's power (base + counters) into the ability's x before the
        // sacrifice stripped its battlefield state.
        apply_effect(g, ctx, &Effect::DealDamage { amount: ctx.x as i32, to: Scope::Target(0) });
    }
}

/// Magic Pot: "{2}, {T}: Exile target card from a graveyard."
struct MagicPot;

impl CardBehavior for MagicPot {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}")
            .tap()
            .target(TargetRequirement::new(TargetKind::CardInGraveyard))
            .effect(Effect::Exile { what: Scope::Target(0) })]
    }
}

/// Ring of the Lucii: "{2}, {T}, Pay 1 life: Tap target nonland permanent."
struct RingOfTheLucii;

impl CardBehavior for RingOfTheLucii {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}")
            .tap()
            .pay_life(1)
            .target(TargetRequirement::new(TargetKind::NonlandPermanent))
            .effect(Effect::Tap { what: Scope::Target(0) })]
    }
}

fn has_subtype(g: &Game, o: ObjId, name: &str) -> bool {
    mtg_core::rules::has_subtype_derived(g, o, name)
}

// ------------------------------------------------- cycling and cost machinery

/// Stage number for the landcycling library pick. Offset far above anything an
/// inner behavior uses so wrapped behaviors' own stages never collide with it.
const CYCLE_STAGE: u16 = 100;

/// Wrap any behavior with cycling (CR 702.29): a hand ability that pays mana,
/// discards the card, and either draws (`search: None`) or tutors a land of
/// the given subtype to hand (landcycling). Everything else delegates to the
/// wrapped behavior, so an ETB creature keeps its trigger.
struct WithCycling {
    inner: Option<Box<dyn CardBehavior>>,
    cost: &'static str,
    /// Land subtype to search for; `None` is plain cycling's draw.
    search: Option<&'static str>,
}

impl WithCycling {
    fn plain(cost: &'static str, inner: Option<Box<dyn CardBehavior>>) -> Box<Self> {
        Box::new(WithCycling { inner, cost, search: None })
    }
    fn land(
        cost: &'static str,
        subtype: &'static str,
        inner: Option<Box<dyn CardBehavior>>,
    ) -> Box<Self> {
        Box::new(WithCycling { inner, cost, search: Some(subtype) })
    }
    fn library_picks(&self, g: &Game, p: PlayerId) -> Vec<Pick> {
        let Some(ty) = self.search else { return Vec::new() };
        let mut picks: Vec<Pick> = g
            .zone(mtg_core::ids::ZoneKind::Library, p)
            .iter()
            .copied()
            .filter(|&o| has_subtype(g, o, ty))
            .map(Pick::Object)
            .collect();
        // A search for a revealed card may fail to find (CR 701.23c).
        picks.push(Pick::Decline);
        picks
    }
}

impl CardBehavior for WithCycling {
    fn hand_abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new(self.cost)]
    }
    fn resolve_hand_activated_staged(
        &self,
        g: &mut Game,
        _index: usize,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match self.search {
            None => {
                mtg_core::rules::draw_card(g, ctx.controller);
                Resolution::Done
            }
            Some(_) => {
                if self.library_picks(g, ctx.controller).len() > 1 {
                    Resolution::NeedsChoice { player: ctx.controller, stage: CYCLE_STAGE }
                } else {
                    // Nothing to find; the library is still shuffled.
                    mtg_core::rules::shuffle_library(g, ctx.controller);
                    Resolution::Done
                }
            }
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        if stage == CYCLE_STAGE {
            self.library_picks(g, g.controller(source))
        } else {
            self.inner.as_ref().map_or(Vec::new(), |b| b.choice_options(g, source, stage))
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        if stage == CYCLE_STAGE {
            if let Pick::Object(o) = pick {
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Hand, owner));
            }
            mtg_core::rules::shuffle_library(g, ctx.controller);
            Resolution::Done
        } else {
            self.inner
                .as_ref()
                .map_or(Resolution::Done, |b| b.resume(g, ctx, stage, pick))
        }
    }

    // ---- pure delegation below: the card is otherwise its inner behavior.
    fn targets(&self, g: &Game, source: ObjId) -> Vec<TargetRequirement> {
        self.inner.as_ref().map_or(Vec::new(), |b| b.targets(g, source))
    }
    fn target_legal(&self, g: &Game, source: ObjId, idx: usize, t: Target) -> bool {
        self.inner.as_ref().map_or(true, |b| b.target_legal(g, source, idx, t))
    }
    fn castable(&self, g: &Game, source: ObjId) -> bool {
        self.inner.as_ref().map_or(true, |b| b.castable(g, source))
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if let Some(b) = &self.inner {
            b.resolve(g, ctx);
        }
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        self.inner.as_ref().map_or(Resolution::Done, |b| b.resolve_staged(g, ctx))
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        self.inner.as_ref().map_or(false, |b| b.triggers_on(kind))
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        self.inner.as_ref().map_or(Vec::new(), |b| b.trigger_targets(g, kind, source))
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        self.inner
            .as_ref()
            .map_or(Resolution::Done, |b| b.resolve_trigger_staged(g, kind, source, ctx))
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.inner.as_ref().map_or((0, 0), |b| b.static_pt_bonus(g, self_obj, other))
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        self.inner
            .as_ref()
            .map_or(Keywords::EMPTY, |b| b.static_keyword_grant(g, self_obj, other))
    }
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.as_ref().map_or(Vec::new(), |b| b.abilities(g, source))
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        self.inner
            .as_ref()
            .map_or(Resolution::Done, |b| b.resolve_activated_staged(g, index, source, ctx))
    }
}

/// Choco-Comet: X damage to any target, plus the landfall Bird either way —
/// unless the one target is gone, in which case the whole spell fizzles
/// (CR 608.2b: all targets illegal, nothing resolves, no Bird).
struct ChocoComet;

impl CardBehavior for ChocoComet {
    fn has_x_cost(&self) -> bool {
        true
    }
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::AnyTarget)]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        match ctx.target(0) {
            Target::Object(o) if !g.on_battlefield(o) => return,
            Target::None => return,
            _ => {}
        }
        apply_effect(g, ctx, &Effect::DealDamage { amount: ctx.x as i32, to: Scope::Target(0) });
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Bird", count: 1, who: Scope::You });
    }
}

/// Syncopate: counter unless its controller pays {X}; exile on counter.
///
/// The pay-or-decline is the target's controller's decision at resolution,
/// surfaced through the choice machinery: Decline concedes the counter, and
/// each distinct way of paying {X} (tapping which sources) is its own pick.
struct Syncopate;

impl Syncopate {
    /// Deterministic payment enumeration for the payer, recomputed identically
    /// in `choice_options` and `resume`.
    fn payments(g: &Game, payer: PlayerId, x: u32) -> Vec<mtg_core::mana::Payment> {
        let options = mtg_core::movegen::mana_options(g, payer);
        let mut cost = mtg_core::mana::ManaCost::FREE;
        cost.generic = x.min(u8::MAX as u32) as u8;
        mtg_core::mana::ManaSolver::payments(&options, &cost, 4)
    }
    fn counter_with_exile(g: &mut Game, target: ObjId) {
        if g.card(target).cant_be_countered {
            return;
        }
        if g.zone_of(target) == mtg_core::ids::ZoneKind::Stack {
            let owner = g.objects.owner[target.idx()];
            g.set_ability_kind(target, 0);
            g.set_x_value(target, 0);
            g.move_to_zone(target, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner));
        }
    }
}

impl CardBehavior for Syncopate {
    fn has_x_cost(&self) -> bool {
        true
    }
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::SpellOnStack)]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(spell) = ctx.target(0).object() else { return Resolution::Done };
        if g.zone_of(spell) != mtg_core::ids::ZoneKind::Stack {
            return Resolution::Done; // fizzled
        }
        if g.card(spell).cant_be_countered {
            return Resolution::Done;
        }
        let payer = g.controller(spell);
        if Self::payments(g, payer, ctx.x).is_empty() && ctx.x > 0 {
            // Cannot pay: countered outright, no decision to offer.
            Self::counter_with_exile(g, spell);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: payer, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        // `source` here is the Syncopate object itself (not an ability).
        let ctx_x = g.objects.x_value[source.idx()] as u32;
        let Some(spell) = g.stack_targets(source).first().and_then(|t| t.object()) else {
            return vec![Pick::Decline];
        };
        let payer = g.controller(spell);
        let n = Self::payments(g, payer, ctx_x).len().min(u8::MAX as usize);
        let mut picks: Vec<Pick> = (0..n as u8).map(Pick::Index).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let Some(spell) = ctx.target(0).object() else { return Resolution::Done };
        match pick {
            Pick::Decline => Self::counter_with_exile(g, spell),
            Pick::Index(i) => {
                let payer = g.controller(spell);
                let payments = Self::payments(g, payer, ctx.x);
                if let Some(payment) = payments.get(i as usize) {
                    let mut pool = g.players[payer.idx()].pool;
                    mtg_core::movegen::pay_taps(g, payment, &mut pool);
                    let mut cost = mtg_core::mana::ManaCost::FREE;
                    cost.generic = ctx.x.min(u8::MAX as u32) as u8;
                    let paid = pool.try_spend(&cost);
                    debug_assert!(paid, "offered an unpayable Syncopate ransom");
                    g.set_pool(payer, pool);
                }
                // Paid: the spell stays.
            }
            Pick::Object(_) => {}
        }
        Resolution::Done
    }
}

/// Vayne's Treachery: kicker as two modes — the kicked mode's extra cost
/// sacrifices an artifact or creature, chosen at cast (CR 601.2h).
struct VaynesTreachery;

impl CardBehavior for VaynesTreachery {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["unkicked", "kicked"]
    }
    fn extra_cost_candidates(&self, g: &Game, source: ObjId, mode: u8) -> Option<Vec<ObjId>> {
        if mode == 0 {
            return None;
        }
        let caster = g.objects.controller[source.idx()];
        Some(g.permanents_of(caster).filter(|&o| is_creature_or_artifact(g, o)).collect())
    }
    fn pay_extra_cost(&self, g: &mut Game, _source: ObjId, _mode: u8, obj: ObjId) {
        mtg_core::rules::sacrifice_permanent(g, obj); // a sacrifice: dies triggers fire
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let n: i16 = if g.spell_mode(ctx.source) == 1 { -6 } else { -2 };
        apply_effect(
            g,
            ctx,
            &Effect::PumpUntilEndOfTurn { power: n, toughness: n, what: Scope::Target(0) },
        );
    }
}

/// Chocobo Kick: one-sided fight, doubled when kicked (the kicker bounces one
/// of your lands).
struct ChocoboKick;

impl CardBehavior for ChocoboKick {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![
            TargetRequirement::new(TargetKind::Creature).yours(),
            TargetRequirement::new(TargetKind::Creature).opponent(),
        ]
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["unkicked", "kicked"]
    }
    fn extra_cost_candidates(&self, g: &Game, source: ObjId, mode: u8) -> Option<Vec<ObjId>> {
        if mode == 0 {
            return None;
        }
        let caster = g.objects.controller[source.idx()];
        Some(
            g.permanents_of(caster)
                .filter(|&o| g.card(o).types.has(TypeSet::LAND))
                .collect(),
        )
    }
    fn pay_extra_cost(&self, g: &mut Game, _source: ObjId, _mode: u8, obj: ObjId) {
        let owner = g.objects.owner[obj.idx()];
        g.move_to_zone(obj, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Hand, owner));
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let (Some(mine), Some(theirs)) = (ctx.target(0).object(), ctx.target(1).object()) else {
            return;
        };
        if !g.on_battlefield(mine) || !g.on_battlefield(theirs) {
            return; // the damage needs both the source creature and the victim
        }
        let (power, _) = mtg_core::rules::derived_pt(g, mine);
        if power <= 0 {
            return;
        }
        let amount = if g.spell_mode(ctx.source) == 1 { power * 2 } else { power };
        // Damage dealt *by the creature*: its deathtouch and lifelink apply
        // (CR 702.2, 702.15), not the spell's.
        g.add_damage(theirs, amount as u16);
        let k = mtg_core::rules::derived_keywords(g, mine);
        if k.has(Keywords::DEATHTOUCH) {
            g.add_flag(theirs, mtg_core::state::ObjFlags::DEALT_DEATHTOUCH);
        }
        if k.has(Keywords::LIFELINK) {
            mtg_core::rules::gain_life(g, ctx.controller, amount as i32);
        }
    }
}

/// Malboro's Bad Breath: each opponent discards (their pick), loses 2 life,
/// and exiles the top three cards of their library.
struct Malboro;

impl Malboro {
    fn aftermath(g: &mut Game, victim: PlayerId) {
        mtg_core::rules::lose_life(g, victim, 2);
        for _ in 0..3 {
            let Some(&top) = g.library(victim).last() else { break };
            g.move_to_zone(top, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, victim));
        }
    }
}

impl CardBehavior for Malboro {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EntersBattlefield {
            return Resolution::Done;
        }
        let opp = ctx.controller.opponent();
        if g.hand(opp).is_empty() {
            Self::aftermath(g, opp);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: opp, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source).opponent())
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        Self::aftermath(g, ctx.controller.opponent());
        Resolution::Done
    }
}

// -------------------------------------------------- stun & keyword counters

/// Ice Flan's ETB: tap target artifact or creature an opponent controls and
/// stun it. (The islandcycling half is the `WithCycling` wrapper.)
struct IceFlan;

impl CardBehavior for IceFlan {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::ArtifactOrCreature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                g.add_stun_counters(o, 1);
            }
        }
    }
}

/// Tonberry: enters tapped and stunned; has first strike and deathtouch only
/// on its controller's turn.
struct Tonberry;

impl CardBehavior for Tonberry {
    fn enters_adjust(&self, g: &mut Game, obj: ObjId) {
        g.add_flag(obj, mtg_core::state::ObjFlags::TAPPED);
        g.add_stun_counters(obj, 1);
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if other == self_obj && g.active == g.controller(self_obj) {
            Keywords::FIRST_STRIKE.union(Keywords::DEATHTOUCH)
        } else {
            Keywords::EMPTY
        }
    }
}

/// Omega, Heartless Evolution: Wave Cannon — tap up to one target nonland
/// permanent the opponent controls, put X stun counters on it, gain X life,
/// X = your nonbasic lands.
struct Omega;

impl CardBehavior for Omega {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::NonlandPermanent).opponent().optional()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        let x = g
            .permanents_of(ctx.controller)
            .filter(|&o| {
                g.card(o).types.has(TypeSet::LAND)
                    && !g.card(o).supertypes.has(mtg_core::card::SuperTypes::BASIC)
            })
            .count() as u16;
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) && x > 0 {
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                g.add_stun_counters(o, x.min(u8::MAX as u16) as u8);
            } else if g.on_battlefield(o) {
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            }
        }
        mtg_core::rules::gain_life(g, ctx.controller, x as i32);
    }
}

/// Ultros, Obnoxious Octopus: two separate cast triggers on the same event,
/// with different mana-spent thresholds (the multi-instance trigger case).
struct Ultros;

impl CardBehavior for Ultros {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn trigger_instances(&self, kind: TriggerKind) -> u8 {
        if kind == TriggerKind::CastNoncreature { 2 } else { 1 }
    }
    fn trigger_fires(&self, _g: &Game, kind: TriggerKind, instance: u8, _source: ObjId, x: Option<u16>) -> bool {
        if kind != TriggerKind::CastNoncreature {
            return true;
        }
        // Intervening "if" (CR 603.4): below the threshold the trigger never
        // exists.
        let spent = x.unwrap_or(0);
        if instance == 0 { spent >= 4 } else { spent >= 8 }
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        // Instance zero only (the default instance-aware wrapper handles it):
        // the eight-mana trigger has no target.
        if kind == TriggerKind::CastNoncreature {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::CastNoncreature {
            return;
        }
        match mtg_core::rules::trigger_instance(g, ctx.source) {
            0 => {
                // Re-checked at resolution as well (CR 603.4).
                if ctx.x >= 4 {
                    if let Some(o) = ctx.target(0).object() {
                        if g.on_battlefield(o) {
                            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                            g.add_stun_counters(o, 1);
                        }
                    }
                }
            }
            _ => {
                if ctx.x >= 8 && g.on_battlefield(source) {
                    mtg_core::rules::put_plus_counters(g, source, 8);
                }
            }
        }
    }
}

/// Capital City's costed mana ability: "{1}, {T}: Add one mana of any color"
/// is five mana abilities, one per color (CR 605.1a). The {T}: Add {C} half
/// is data; the cycling half is the wrapper.
struct CapitalCity;

impl CardBehavior for CapitalCity {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        [Color::White, Color::Blue, Color::Black, Color::Red, Color::Green]
            .into_iter()
            .map(|c| AbilitySpec::new("{1}").tap().mana(c))
            .collect()
    }
}

/// Cid, Timeless Artificer: artifact creatures and Heroes you control get
/// +1/+1 for each Artificer you control and each Artificer card in your
/// graveyard. (The any-number-of-copies line is a deck-construction rule;
/// `build_deck` imposes no copy cap, so nothing polices it away.)
struct Cid;

impl Cid {
    fn artificer_count(g: &Game, p: PlayerId) -> i16 {
        let on_field = g
            .permanents_of(p)
            .filter(|&o| has_subtype(g, o, "Artificer"))
            .count();
        let in_grave = g
            .zone(mtg_core::ids::ZoneKind::Graveyard, p)
            .iter()
            .filter(|&&o| g.card(o).subtypes.iter().any(|s| g.db.subtype_name(*s) == "Artificer"))
            .count();
        (on_field + in_grave) as i16
    }
}

impl CardBehavior for Cid {
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        let p = g.controller(self_obj);
        if g.controller(other) != p || !g.on_battlefield(other) {
            return (0, 0);
        }
        let ty = g.card(other).types;
        let eligible = (ty.has(TypeSet::ARTIFACT) && ty.has(TypeSet::CREATURE))
            || (ty.has(TypeSet::CREATURE) && has_subtype(g, other, "Hero"));
        if !eligible {
            return (0, 0);
        }
        let n = Self::artificer_count(g, p);
        (n, n)
    }
}

/// Aerith Rescue Mission: modal — three Heroes, or tap up to three targets
/// and stun one of them (the "which one" is its controller's pick at
/// resolution).
struct AerithRescueMission;

impl CardBehavior for AerithRescueMission {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode == 1 {
            vec![TargetRequirement::new(TargetKind::Creature).optional(); 3]
        } else {
            Vec::new()
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Take the Elevator", "Take 59 Flights of Stairs"]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        if g.spell_mode(ctx.source) == 0 {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Hero", count: 3, who: Scope::You },
            );
            return Resolution::Done;
        }
        let chosen: Vec<ObjId> = ctx
            .targets
            .iter()
            .filter_map(|t| t.object())
            .filter(|&o| g.on_battlefield(o))
            .collect();
        for &o in &chosen {
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
        }
        match chosen.len() {
            0 => Resolution::Done,
            1 => {
                g.add_stun_counters(chosen[0], 1);
                Resolution::Done
            }
            _ => Resolution::NeedsChoice { player: ctx.controller, stage: 0 },
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        g.stack_targets(source)
            .iter()
            .filter_map(|t| t.object())
            .filter(|&o| g.on_battlefield(o))
            .map(Pick::Object)
            .collect()
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                g.add_stun_counters(o, 1);
            }
        }
        Resolution::Done
    }
}

/// Rydia's Return: team pump, or dig up to two permanent cards back to hand.
struct RydiasReturn;

impl CardBehavior for RydiasReturn {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode == 1 {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional(); 2]
        } else {
            Vec::new()
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["team +3/+3", "return permanents"]
    }
    fn target_legal(&self, g: &Game, _source: ObjId, _idx: usize, t: Target) -> bool {
        t.object().map_or(true, |o| g.card(o).types.is_permanent())
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if g.spell_mode(ctx.source) == 0 {
            apply_effect(
                g,
                ctx,
                &Effect::PumpUntilEndOfTurn { power: 3, toughness: 3, what: Scope::CreaturesYouControl },
            );
            return;
        }
        for t in &ctx.targets {
            if let Some(o) = t.object() {
                // Still where the target was legal: a card that left the
                // graveyard in response is an illegal target (CR 608.2b).
                if g.zone_of(o) == mtg_core::ids::ZoneKind::Graveyard {
                    let owner = g.objects.owner[o.idx()];
                    mtg_core::rules::leave_graveyard(
                        g,
                        o,
                        mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Hand, owner),
                    );
                }
            }
        }
    }
}

/// Fight On!: up to two creature cards back from the graveyard.
struct FightOn;

impl CardBehavior for FightOn {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional(); 2]
    }
    fn target_legal(&self, g: &Game, _source: ObjId, _idx: usize, t: Target) -> bool {
        t.object().map_or(true, |o| is_creature_card(g, o))
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        for t in &ctx.targets {
            if let Some(o) = t.object() {
                if g.zone_of(o) == mtg_core::ids::ZoneKind::Graveyard {
                    let owner = g.objects.owner[o.idx()];
                    mtg_core::rules::leave_graveyard(
                        g,
                        o,
                        mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Hand, owner),
                    );
                }
            }
        }
    }
}

// ------------------------------------- cost reduction, crystals, replacements

/// The Wind Crystal: white discount, doubled life gain, and a team blessing.
struct WindCrystal;

impl CardBehavior for WindCrystal {
    fn spell_cost_reduction(&self, g: &Game, _self_obj: ObjId, spell: ObjId) -> u8 {
        if g.card(spell).colors.has(Color::White) { 1 } else { 0 }
    }
    fn replace_life_gain(&self, _g: &Game, _self_obj: ObjId, amount: i32) -> i32 {
        amount * 2
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{W}{W}").tap().effect(Effect::GrantKeywordsUntilEndOfTurn {
            keywords: Keywords::FLYING.union(Keywords::LIFELINK),
            what: Scope::CreaturesYouControl,
        })]
    }
}

/// The Earth Crystal: green discount, doubled +1/+1 counters on your
/// creatures, and a two-counter distribution (each split is its own ability
/// index — that IS the distribution choice).
struct EarthCrystal;

impl CardBehavior for EarthCrystal {
    fn spell_cost_reduction(&self, g: &Game, _self_obj: ObjId, spell: ObjId) -> u8 {
        if g.card(spell).colors.has(Color::Green) { 1 } else { 0 }
    }
    fn replace_plus_counters(&self, g: &Game, self_obj: ObjId, target: ObjId, n: i16) -> i16 {
        if g.controller(target) == g.controller(self_obj) && g.is_creature(target) {
            n * 2
        } else {
            n
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![
            // Both counters on one creature...
            AbilitySpec::new("{4}{G}{G}")
                .tap()
                .target(TargetRequirement::new(TargetKind::Creature).yours()),
            // ...or one counter on each of two.
            AbilitySpec::new("{4}{G}{G}")
                .tap()
                .target(TargetRequirement::new(TargetKind::Creature).yours())
                .target(TargetRequirement::new(TargetKind::Creature).yours()),
        ]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        let per_target = if index == 0 { 2 } else { 1 };
        for t in &ctx.targets {
            if let Some(o) = t.object() {
                if g.on_battlefield(o) {
                    // Through the funnel: the crystal doubles its own ability.
                    mtg_core::rules::put_plus_counters(g, o, per_target);
                }
            }
        }
    }
}

/// The Fire Crystal: red discount, team haste, and a short-lived copy.
struct FireCrystal;

impl CardBehavior for FireCrystal {
    fn spell_cost_reduction(&self, g: &Game, _self_obj: ObjId, spell: ObjId) -> u8 {
        if g.card(spell).colors.has(Color::Red) { 1 } else { 0 }
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if g.controller(other) == g.controller(self_obj)
            && g.on_battlefield(other)
            && g.is_creature(other)
        {
            Keywords::HASTE
        } else {
            Keywords::EMPTY
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{R}{R}")
            .tap()
            .target(TargetRequirement::new(TargetKind::Creature).yours())]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        let Some(original) = ctx.target(0).object() else { return };
        if !g.on_battlefield(original) {
            return;
        }
        // A token copy copies the printed card (CR 707.2); the delayed
        // "sacrifice it at the beginning of the next end step" rides a flag
        // that the next end step turns into a real trigger (CR 603.7).
        let card = g.objects.card[original.idx()];
        let t = g.create_object(
            card,
            ctx.controller,
            mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, ctx.controller),
            true,
        );
        g.add_flag(t, mtg_core::state::ObjFlags::SUMMONING_SICK);
        g.add_flag(t, mtg_core::state::ObjFlags::SAC_AT_END_STEP);
        mtg_core::rules::on_permanent_entered(g, t);
    }
}

/// The Water Crystal: blue discount, mills-plus-four, and a hand-sized mill.
struct WaterCrystal;

impl CardBehavior for WaterCrystal {
    fn spell_cost_reduction(&self, g: &Game, _self_obj: ObjId, spell: ObjId) -> u8 {
        if g.card(spell).colors.has(Color::Blue) { 1 } else { 0 }
    }
    fn replace_mill(&self, g: &Game, self_obj: ObjId, victim: PlayerId, n: u32) -> u32 {
        if victim == g.controller(self_obj).opponent() { n + 4 } else { n }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{U}{U}").tap()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index == 0 {
            let n = g.hand(ctx.controller).len() as u32;
            mtg_core::rules::mill_cards(g, ctx.controller.opponent(), n);
        }
    }
}

/// The Darkness Crystal: black discount; opposing nontoken creatures don't
/// die, they get taken (exiled with the crystal, 2 life); and the crystal can
/// later put a taken creature onto your battlefield.
struct DarknessCrystal;

impl CardBehavior for DarknessCrystal {
    fn spell_cost_reduction(&self, g: &Game, _self_obj: ObjId, spell: ObjId) -> u8 {
        if g.card(spell).colors.has(Color::Black) { 1 } else { 0 }
    }
    fn replace_death(&self, g: &mut Game, self_obj: ObjId, dying: ObjId) -> bool {
        let me = g.controller(self_obj);
        if g.controller(dying) == me
            || g.has_flag(dying, mtg_core::state::ObjFlags::TOKEN)
            || !g.is_creature(dying)
        {
            return false;
        }
        let owner = g.objects.owner[dying.idx()];
        g.move_to_zone(dying, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner));
        // Tracked *after* the zone-change strip: "exiled with The Darkness
        // Crystal" is an association with this particular crystal object.
        g.set_attached_to(dying, self_obj);
        mtg_core::rules::gain_life(g, me, 2);
        true
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{B}{B}").tap().target_filtered(
            TargetRequirement::new(TargetKind::CardInExile),
            |g, src, o| g.objects.attached_to[o.idx()] == src && is_creature_card(g, o),
        )]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        let Some(o) = ctx.target(0).object() else { return };
        if g.zone_of(o) != mtg_core::ids::ZoneKind::Exile {
            return; // left exile before resolution; fizzle
        }
        g.set_attached_to(o, mtg_core::ids::ObjId::NONE);
        g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, ctx.controller));
        g.set_controller(o, ctx.controller);
        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(o, ts);
        mtg_core::rules::put_plus_counters(g, o, 2);
        mtg_core::rules::on_permanent_entered(g, o);
    }
}

/// Valkyrie Aerial Unit: affinity for artifacts; ETB surveil 2, decomposed
/// into exact picks — the fate of each of the top two cards, then their
/// order if both stay.
struct ValkyrieAerialUnit;

impl ValkyrieAerialUnit {
    const DECIDE_A: u16 = 0;
    const DECIDE_B_AFTER_KEEP: u16 = 1;
    const DECIDE_B_AFTER_MILL: u16 = 2;
    const ORDER_BOTH: u16 = 3;
}

impl CardBehavior for ValkyrieAerialUnit {
    fn self_cost_reduction(&self, g: &Game, spell: ObjId) -> u8 {
        g.permanents_of(g.controller(spell))
            .filter(|&o| g.card(o).types.has(TypeSet::ARTIFACT))
            .count()
            .min(u8::MAX as usize) as u8
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EntersBattlefield || g.library(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: Self::DECIDE_A }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        // Every stage is a binary pick: Index(0) = keep/keep-order,
        // Index(1) = graveyard/swap.
        vec![Pick::Index(0), Pick::Index(1)]
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        let yard = pick == Pick::Index(1);
        match stage {
            Self::DECIDE_A => {
                let had_second = g.library(p).len() >= 2;
                if yard {
                    mtg_core::rules::mill_card(g, p);
                }
                if !had_second {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice {
                    player: p,
                    stage: if yard { Self::DECIDE_B_AFTER_MILL } else { Self::DECIDE_B_AFTER_KEEP },
                }
            }
            Self::DECIDE_B_AFTER_MILL => {
                // A went to the yard, so B is now the top card.
                if yard {
                    mtg_core::rules::mill_card(g, p);
                }
                Resolution::Done
            }
            Self::DECIDE_B_AFTER_KEEP => {
                let n = g.library(p).len();
                let b = g.library(p)[n - 2];
                if yard {
                    let owner = g.objects.owner[b.idx()];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Graveyard, owner));
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: p, stage: Self::ORDER_BOTH }
            }
            Self::ORDER_BOTH => {
                if yard {
                    // Swap the top two: re-appending the second card puts it
                    // on top (the library is stored bottom-first).
                    let n = g.library(p).len();
                    let b = g.library(p)[n - 2];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Library, p));
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
}

/// Bartz and Boko: affinity for Birds, and a flock-sized ETB volley.
struct BartzAndBoko;

impl CardBehavior for BartzAndBoko {
    fn self_cost_reduction(&self, g: &Game, spell: ObjId) -> u8 {
        g.permanents_of(g.controller(spell))
            .filter(|&o| g.is_creature(o) && has_subtype(g, o, "Bird"))
            .count()
            .min(u8::MAX as usize) as u8
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        let Some(victim) = ctx.target(0).object() else { return };
        if !g.on_battlefield(victim) {
            return;
        }
        // "Each other Bird you control deals damage equal to its power":
        // each bird is its own damage source, so each bird's own deathtouch
        // and lifelink apply (CR 702.2, 702.15).
        let birds: Vec<ObjId> = g
            .permanents_of(ctx.controller)
            .filter(|&o| o != source && g.is_creature(o) && has_subtype(g, o, "Bird"))
            .collect();
        for bird in birds {
            if !g.on_battlefield(victim) {
                break;
            }
            let (power, _) = mtg_core::rules::derived_pt(g, bird);
            if power <= 0 {
                continue;
            }
            g.add_damage(victim, power as u16);
            let k = mtg_core::rules::derived_keywords(g, bird);
            if k.has(Keywords::DEATHTOUCH) {
                g.add_flag(victim, mtg_core::state::ObjFlags::DEALT_DEATHTOUCH);
            }
            if k.has(Keywords::LIFELINK) {
                mtg_core::rules::gain_life(g, ctx.controller, power as i32);
            }
        }
    }
}

/// Diamond Weapon: cheaper per permanent card in your graveyard, and immune
/// to combat damage.
struct DiamondWeapon;

impl CardBehavior for DiamondWeapon {
    fn self_cost_reduction(&self, g: &Game, spell: ObjId) -> u8 {
        g.zone(mtg_core::ids::ZoneKind::Graveyard, g.controller(spell))
            .iter()
            .filter(|&&o| g.card(o).types.is_permanent())
            .count()
            .min(u8::MAX as usize) as u8
    }
    fn combat_damage_immune(&self) -> bool {
        true
    }
}

/// Travel the Overworld: affinity for Towns; draw four.
struct TravelTheOverworld;

impl CardBehavior for TravelTheOverworld {
    fn self_cost_reduction(&self, g: &Game, spell: ObjId) -> u8 {
        g.permanents_of(g.controller(spell))
            .filter(|&o| has_subtype(g, o, "Town"))
            .count()
            .min(u8::MAX as usize) as u8
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::DrawCards { count: 4, who: Scope::You });
    }
}

/// Fate of the Sun-Cryst: the {2} discount against a tapped creature is
/// mandatory, so the two prices are two disjoint modes — full price may not
/// aim at what the discount must.
struct FateOfTheSunCryst;

impl FateOfTheSunCryst {
    fn tapped_creature(g: &Game, o: ObjId) -> bool {
        g.is_creature(o) && g.has_flag(o, mtg_core::state::ObjFlags::TAPPED)
    }
}

impl CardBehavior for FateOfTheSunCryst {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::NonlandPermanent)]
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        if mode == 1 {
            mtg_core::mana::ManaCost::parse("{2}{W}")
        } else {
            None
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["full price", "discounted vs tapped"]
    }
    fn mode_target_legal(&self, g: &Game, _source: ObjId, mode: u8, _idx: usize, t: Target) -> bool {
        match t.object() {
            Some(o) => Self::tapped_creature(g, o) == (mode == 1),
            None => true,
        }
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::Destroy { what: Scope::Target(0) });
    }
}

// ------------------------------------------------------------------ vehicles

/// Magitek Armor: ETB Hero token; Crew 1.
struct MagitekArmor;

impl CardBehavior for MagitekArmor {
    fn crew_cost(&self) -> u8 {
        1
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            apply_effect(g, ctx, &Effect::CreateToken { card_name: "Hero", count: 1, who: Scope::You });
        }
    }
}

/// Magicked Card: the transformed face of Sidequest: Card Collection.
/// Flying is data; all the code is Crew 1.
struct MagickedCard;

impl CardBehavior for MagickedCard {
    fn crew_cost(&self) -> u8 {
        1
    }
}

/// Balamb Garden, Airborne: attacks -> draw; Crew 1.
struct BalambGardenAirborne;

impl CardBehavior for BalambGardenAirborne {
    fn crew_cost(&self) -> u8 {
        1
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::Attacks {
            mtg_core::rules::draw_card(g, ctx.controller);
        }
    }
}

/// Balamb Garden, SeeD Academy: the land face. The transform activation costs
/// {1} less per *other* Town, computed against the live board.
struct BalambGardenSeeD;

impl CardBehavior for BalambGardenSeeD {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        let ctrl = g.controller(source);
        let towns = g
            .permanents_of(ctrl)
            .filter(|&o| o != source && has_subtype(g, o, "Town"))
            .count();
        let cost = format!("{{{}}}{{G}}{{U}}", 5usize.saturating_sub(towns));
        vec![AbilitySpec::new(&cost).tap()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 && g.on_battlefield(source) {
            mtg_core::rules::transform(g, source);
        }
    }
}

/// Adventurer's Airship: attacks -> draw then discard (the discard is a real
/// pick); Crew 2.
struct AdventurersAirship;

impl CardBehavior for AdventurersAirship {
    fn crew_cost(&self) -> u8 {
        2
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Attacks {
            return Resolution::Done;
        }
        mtg_core::rules::draw_card(g, ctx.controller);
        if g.hand(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        Resolution::Done
    }
}

/// The Prima Vista: animates itself off a big noncreature spell — the same
/// until-end-of-turn animation crewing grants; Crew 2.
struct PrimaVista;

impl CardBehavior for PrimaVista {
    fn crew_cost(&self) -> u8 {
        2
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn trigger_fires(&self, _g: &Game, kind: TriggerKind, _instance: u8, _source: ObjId, x: Option<u16>) -> bool {
        kind != TriggerKind::CastNoncreature || x.unwrap_or(0) >= 4
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CastNoncreature && ctx.x >= 4 && g.on_battlefield(source) {
            g.add_flag(source, mtg_core::state::ObjFlags::ANIMATED);
        }
    }
}

/// Phantom Train: no crew at all — it animates by eating another artifact or
/// creature, and rides the rails as a Spirit while animated.
struct PhantomTrain;

impl CardBehavior for PhantomTrain {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("").sac_other(is_creature_or_artifact)]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
            g.add_flag(source, mtg_core::state::ObjFlags::ANIMATED);
        }
    }
    fn granted_subtypes(
        &self,
        g: &Game,
        self_obj: ObjId,
        other: ObjId,
    ) -> Vec<mtg_core::card::SubtypeId> {
        // "... becomes a Spirit artifact creature in addition to its other
        // types until end of turn": the subtype lasts exactly as long as the
        // animation flag.
        if self_obj == other && g.has_flag(self_obj, mtg_core::state::ObjFlags::ANIMATED) {
            g.db.find_subtype("Spirit").into_iter().collect()
        } else {
            Vec::new()
        }
    }
}

/// Sidequest: Card Collection: ETB draw three, discard two (two real picks);
/// at your end step with eight or more cards in your graveyard, transform
/// into Magicked Card.
struct SidequestCardCollection;

impl CardBehavior for SidequestCardCollection {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::EndStep)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::EntersBattlefield => {
                for _ in 0..3 {
                    mtg_core::rules::draw_card(g, ctx.controller);
                }
                if g.hand(ctx.controller).is_empty() {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::EndStep => {
                // "At the beginning of *your* end step, if eight or more
                // cards are in your graveyard" — condition re-checked at
                // resolution (CR 603.4).
                if g.active == ctx.controller
                    && g.zone(mtg_core::ids::ZoneKind::Graveyard, ctx.controller).len() >= 8
                    && g.on_battlefield(source)
                {
                    mtg_core::rules::transform(g, source);
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        // Two discards: stage 0 chains into stage 1.
        if stage == 0 && !g.hand(ctx.controller).is_empty() {
            Resolution::NeedsChoice { player: ctx.controller, stage: 1 }
        } else {
            Resolution::Done
        }
    }
}

/// Rosa, Resolute White Mage: at the beginning of combat on your turn, a
/// +1/+1 counter and lifelink until end of turn for a creature you control.
struct Rosa;

impl CardBehavior for Rosa {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::BeginCombat
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::BeginCombat {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::BeginCombat {
            return;
        }
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                mtg_core::rules::put_plus_counters(g, o, 1);
                g.grant_keywords_until_eot(o, Keywords::LIFELINK);
            }
        }
    }
}

// ------------------------------------------------------------- modal spells

/// Suplex: modal sorcery. Mode 0 is the damage-with-exile-rider; mode 1
/// exiles an artifact.
struct Suplex;

impl CardBehavior for Suplex {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        match mode {
            0 => vec![TargetRequirement::new(TargetKind::Creature)],
            _ => vec![TargetRequirement::new(TargetKind::Artifact)],
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["3 damage, exile if it dies", "exile artifact"]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        match g.spell_mode(ctx.source) {
            0 => {
                let Some(o) = ctx.target(0).object() else { return };
                if !g.on_battlefield(o) {
                    return; // fizzle
                }
                // "If that creature would die this turn, exile it instead" is
                // a replacement lasting the turn (CR 614.1), not just for the
                // death this damage causes. The marker is granted first so
                // even the immediate lethal case is already replaced.
                g.grant_keywords_until_eot(o, Keywords::EXILES_WHEN_DYING);
                apply_effect(g, ctx, &Effect::DealDamage { amount: 3, to: Scope::Target(0) });
            }
            _ => {
                let Some(o) = ctx.target(0).object() else { return };
                if g.on_battlefield(o) {
                    let owner = g.objects.owner[o.idx()];
                    g.move_to_zone(
                        o,
                        mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner),
                    );
                }
            }
        }
    }
}

/// Thunder Magic: Tiered. One spell, three modes whose only differences are
/// the total cost and the number.
struct ThunderMagic;

impl CardBehavior for ThunderMagic {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        3
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        // Printed {R} plus the tier's additional cost, pre-added.
        mtg_core::mana::ManaCost::parse(match mode {
            0 => "{R}",
            1 => "{3}{R}",
            _ => "{5}{R}{R}",
        })
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Thunder", "Thundara", "Thundaga"]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let amount = match g.spell_mode(ctx.source) {
            0 => 2,
            1 => 4,
            _ => 8,
        };
        apply_effect(g, ctx, &Effect::DealDamage { amount, to: Scope::Target(0) });
    }
}

// ---------------------------------------------------- equipment family, two

/// Raubahn, Bull of Ala Mhigo: ward — pay life equal to his power; attacking
/// lets him toss a piece of your gear onto any attacker.
struct Raubahn;

impl CardBehavior for Raubahn {
    fn ward_cost(&self, _g: &Game, _self_obj: ObjId) -> Option<WardCost> {
        Some(WardCost::LifeEqualPower)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Attacks {
            vec![
                TargetRequirement::new(TargetKind::Permanent).yours().optional(),
                TargetRequirement::new(TargetKind::Creature),
            ]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::Attacks {
            return true;
        }
        match (idx, t.object()) {
            (0, Some(o)) => has_subtype(g, o, "Equipment"),
            (1, Some(o)) => g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING),
            _ => true,
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Attacks {
            return;
        }
        let (Some(gear), Some(rider)) = (ctx.target(0).object(), ctx.target(1).object()) else {
            return;
        };
        if g.on_battlefield(gear) && g.on_battlefield(rider) {
            g.set_attached_to(gear, rider);
        }
    }
}

/// Yuna, Hope of Spira: your-turn blessings for herself and enchantment
/// creatures, and an end-step reanimation with a finality counter — which is
/// the counter-keyword form of exiles-when-dying, so the existing death path
/// already honors it.
struct Yuna;

impl Yuna {
    fn blessed(g: &Game, self_obj: ObjId, other: ObjId) -> bool {
        if g.active != g.controller(self_obj) || g.controller(other) != g.controller(self_obj) {
            return false;
        }
        other == self_obj
            || (g.is_creature(other) && g.card(other).types.has(TypeSet::ENCHANTMENT))
    }
}

impl CardBehavior for Yuna {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if g.on_battlefield(other) && Self::blessed(g, self_obj, other) {
            Keywords::TRAMPLE.union(Keywords::LIFELINK).union(Keywords::WARD)
        } else {
            Keywords::EMPTY
        }
    }
    fn granted_ward(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Option<WardCost> {
        if g.on_battlefield(other) && Self::blessed(g, self_obj, other) {
            Some(WardCost::Mana(2))
        } else {
            None
        }
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EndStep
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EndStep {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::EndStep
            || t.object().map_or(true, |o| g.card(o).types.has(TypeSet::ENCHANTMENT))
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EndStep || g.active != ctx.controller {
            return;
        }
        let Some(o) = ctx.target(0).object() else { return };
        if g.zone_of(o) != ZoneKind::Graveyard {
            return;
        }
        mtg_core::rules::leave_graveyard(
            g,
            o,
            mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, ctx.controller),
        );
        g.set_controller(o, ctx.controller);
        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(o, ts);
        // The finality counter: a keyword counter that exiles on death.
        g.add_counter_keywords(o, Keywords::EXILES_WHEN_DYING);
        mtg_core::rules::on_permanent_entered(g, o);
    }
}

/// Paladin's Arms: the generic Equipment chassis plus a granted ward {1}.
struct PaladinsArms(Equipment);

impl PaladinsArms {
    fn new() -> Self {
        let mut e = Equipment::job("{4}", (2, 1), "Knight");
        e.grants = Keywords::WARD;
        PaladinsArms(e)
    }
}

impl CardBehavior for PaladinsArms {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.0.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.0.resolve_activated(g, index, source, ctx)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        self.0.triggers_on(kind)
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        self.0.trigger_targets(g, kind, source)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        self.0.resolve_trigger(g, kind, source, ctx)
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.0.static_pt_bonus(g, self_obj, other)
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        self.0.static_keyword_grant(g, self_obj, other)
    }
    fn granted_subtypes(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Vec<mtg_core::card::SubtypeId> {
        self.0.granted_subtypes(g, self_obj, other)
    }
    fn granted_ward(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Option<WardCost> {
        if g.objects.attached_to[self_obj.idx()] == other && g.on_battlefield(other) {
            Some(WardCost::Mana(1))
        } else {
            None
        }
    }
}


/// Aettir and Priwen: equipped creature has base P/T X/X, X = your life.
/// Base-setting commutes with counters here (final = X + counters), so the
/// static bonus is the difference against the printed base.
struct AettirAndPriwen;

impl CardBehavior for AettirAndPriwen {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{5}")
            .sorcery()
            .equip()
            .target(TargetRequirement::new(TargetKind::Creature).yours())]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        if index != 0 || !g.on_battlefield(source) {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) {
                g.set_attached_to(source, t);
            }
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if g.objects.attached_to[self_obj.idx()] != other || !g.on_battlefield(other) {
            return (0, 0);
        }
        let x = g.players[g.controller(self_obj).idx()].life.clamp(0, i16::MAX as i32) as i16;
        (
            x - g.objects.base_power[other.idx()],
            x - g.objects.base_toughness[other.idx()],
        )
    }
}

/// Cloud, Midgar Mercenary: an Equipment tutor on entry, and — while
/// equipped — his own and his gear's triggers fire an additional time.
struct CloudMidgar;

impl CloudMidgar {
    fn equipped(g: &Game, cloud: ObjId) -> bool {
        g.battlefield().iter().any(|&e| {
            g.objects.attached_to[e.idx()] == cloud && has_subtype(g, e, "Equipment")
        })
    }
}

impl CardBehavior for CloudMidgar {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EntersBattlefield {
            return Resolution::Done;
        }
        let any = g
            .library(ctx.controller)
            .iter()
            .any(|&o| has_subtype(g, o, "Equipment"));
        if !any {
            mtg_core::rules::shuffle_library(g, ctx.controller);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| has_subtype(g, o, "Equipment"))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
        }
        mtg_core::rules::shuffle_library(g, ctx.controller);
        Resolution::Done
    }
    fn extra_trigger_copies(
        &self,
        g: &Game,
        self_obj: ObjId,
        source: ObjId,
        _kind: TriggerKind,
        _x: Option<u16>,
    ) -> u8 {
        // "If a triggered ability of Cloud or an Equipment attached to it
        // triggers, that ability triggers an additional time" — only while
        // he is equipped.
        if !g.on_battlefield(self_obj) || !Self::equipped(g, self_obj) {
            return 0;
        }
        let of_cloud = source == self_obj;
        let of_his_gear = g.objects.attached_to[source.idx()] == self_obj
            && has_subtype(g, source, "Equipment");
        (of_cloud || of_his_gear) as u8
    }
}

/// Item Shopkeep: whenever you attack, a target attacking equipped creature
/// gains menace.
struct ItemShopkeep;

impl CardBehavior for ItemShopkeep {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YouAttack
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::YouAttack {
            vec![TargetRequirement::new(TargetKind::Creature)]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::YouAttack {
            return true;
        }
        match t.object() {
            Some(o) => {
                g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING)
                    && g.battlefield().iter().any(|&e| {
                        g.objects.attached_to[e.idx()] == o && has_subtype(g, e, "Equipment")
                    })
            }
            None => true,
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::YouAttack {
            return;
        }
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                g.grant_keywords_until_eot(o, Keywords::MENACE);
            }
        }
    }
}

/// Light of Judgment: 6 damage, then optionally smash up to one piece of the
/// victim's gear — a resolution pick, made after the burn.
struct LightOfJudgment;

impl CardBehavior for LightOfJudgment {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(o) = ctx.target(0).object() else { return Resolution::Done };
        if !g.on_battlefield(o) {
            return Resolution::Done;
        }
        apply_effect(g, ctx, &Effect::DealDamage { amount: 6, to: Scope::Target(0) });
        let any_gear = g
            .battlefield()
            .iter()
            .any(|&e| g.objects.attached_to[e.idx()] == o && has_subtype(g, e, "Equipment"));
        if !any_gear {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let Some(victim) = g.stack_targets(source).first().and_then(|t| t.object()) else {
            return vec![Pick::Decline];
        };
        let mut picks: Vec<Pick> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&e| g.objects.attached_to[e.idx()] == victim && has_subtype(g, e, "Equipment"))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "up to one"
        picks
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(e) = pick {
            if g.on_battlefield(e) {
                mtg_core::rules::destroy_permanent(g, e);
            }
        }
        Resolution::Done
    }
}

/// Giott, King of the Dwarves: any Dwarf or Equipment arriving offers a loot
/// (may discard, then draw).
struct Giott;

impl Giott {
    fn offer_loot(g: &Game, p: PlayerId) -> bool {
        !g.hand(p).is_empty()
    }
}

impl CardBehavior for Giott {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(
            kind,
            TriggerKind::EntersBattlefield
                | TriggerKind::OtherCreatureEnters
                | TriggerKind::YourArtifactEnters
        )
    }
    fn trigger_fires(&self, g: &Game, kind: TriggerKind, _instance: u8, _source: ObjId, x: Option<u16>) -> bool {
        // The watched thing must actually be a Dwarf (creatures) or an
        // Equipment (artifacts); Giott's own arrival always counts.
        match kind {
            TriggerKind::OtherCreatureEnters => x
                .map(|v| has_subtype(g, ObjId(v), "Dwarf"))
                .unwrap_or(false),
            TriggerKind::YourArtifactEnters => x
                .map(|v| has_subtype(g, ObjId(v), "Equipment"))
                .unwrap_or(false),
            _ => true,
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if !Self::offer_loot(g, ctx.controller) {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let mut picks = hand_picks(g, g.controller(source));
        picks.push(Pick::Decline); // "you may"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
            mtg_core::rules::draw_card(g, ctx.controller);
        }
        Resolution::Done
    }
}

/// Beatrix, Loyal General: at the beginning of combat, march any number of
/// Equipment onto one creature — one attach pick at a time.
struct Beatrix;

impl Beatrix {
    fn movable_gear(g: &Game, p: PlayerId, target: ObjId) -> Vec<ObjId> {
        g.permanents_of(p)
            .filter(|&e| has_subtype(g, e, "Equipment") && g.objects.attached_to[e.idx()] != target)
            .collect()
    }
}

impl CardBehavior for Beatrix {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::BeginCombat
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::BeginCombat {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::BeginCombat {
            return Resolution::Done;
        }
        let Some(t) = ctx.target(0).object() else { return Resolution::Done };
        if !g.on_battlefield(t) || Self::movable_gear(g, ctx.controller, t).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let Some(t) = g.stack_targets(source).first().and_then(|x| x.object()) else {
            return vec![Pick::Decline];
        };
        let mut picks: Vec<Pick> =
            Self::movable_gear(g, p, t).into_iter().map(Pick::Object).collect();
        picks.push(Pick::Decline); // stop attaching
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let Some(t) = ctx.target(0).object() else { return Resolution::Done };
        match pick {
            Pick::Object(e) if g.on_battlefield(e) && g.on_battlefield(t) => {
                g.set_attached_to(e, t);
                if Self::movable_gear(g, ctx.controller, t).is_empty() {
                    Resolution::Done
                } else {
                    // "Any number": keep offering until a decline.
                    Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
                }
            }
            _ => Resolution::Done,
        }
    }
}

// ----------------------------------------------------- play from elsewhere

/// The Lunar Whale: while it attacked this turn, the top of your library is
/// an open hand. (Looking at the top is free information in this engine.)
struct LunarWhale;

impl CardBehavior for LunarWhale {
    fn crew_cost(&self) -> u8 {
        1
    }
    fn grants_play_from_top(&self, g: &Game, self_obj: ObjId, caster: PlayerId, _card: ObjId) -> bool {
        g.controller(self_obj) == caster
            && g.has_flag(self_obj, mtg_core::state::ObjFlags::ATTACKED_THIS_TURN)
    }
}

/// Traveling Chocobo: lands and Bird spells off the top, and land/Bird
/// arrivals echo their triggers.
struct TravelingChocobo;

impl CardBehavior for TravelingChocobo {
    fn grants_play_from_top(&self, g: &Game, self_obj: ObjId, caster: PlayerId, card: ObjId) -> bool {
        g.controller(self_obj) == caster
            && (g.card(card).types.has(TypeSet::LAND) || has_subtype(g, card, "Bird"))
    }
    fn extra_trigger_copies(
        &self,
        g: &Game,
        self_obj: ObjId,
        source: ObjId,
        kind: TriggerKind,
        x: Option<u16>,
    ) -> u8 {
        if !g.on_battlefield(self_obj) {
            return 0;
        }
        let me = g.controller(self_obj);
        // The entering permanent that caused the trigger: the source itself
        // for its own ETB, the payload for watcher triggers.
        let cause = match kind {
            TriggerKind::EntersBattlefield => Some(source),
            TriggerKind::YourLandEnters
            | TriggerKind::OtherCreatureEnters
            | TriggerKind::YourArtifactEnters => x.map(|v| ObjId(v)),
            _ => None,
        };
        let Some(cause) = cause else { return 0 };
        // "A land or Bird you control entering ... a triggered ability of a
        // permanent you control."
        let qualifying = g.objects.controller[cause.idx()] == me
            && (g.card(cause).types.has(TypeSet::LAND) || has_subtype(g, cause, "Bird"));
        let watcher_mine = g.objects.controller[source.idx()] == me;
        (qualifying && watcher_mine) as u8
    }
}

/// Opera Love Song: applause, or two exiled encores playable until your
/// next end step.
struct OperaLoveSong;

impl CardBehavior for OperaLoveSong {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode == 1 {
            vec![
                TargetRequirement::new(TargetKind::Creature),
                TargetRequirement::new(TargetKind::Creature).optional(),
            ]
        } else {
            Vec::new()
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["exile two, play later", "+2/+0 duet"]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if g.spell_mode(ctx.source) == 1 {
            for t in &ctx.targets {
                if let Some(o) = t.object() {
                    if g.on_battlefield(o) {
                        g.pump_until_eot(o, 2, 0);
                    }
                }
            }
            return;
        }
        let p = ctx.controller;
        for _ in 0..2 {
            let Some(&top) = g.library(p).last() else { break };
            g.move_to_zone(top, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, p));
            mtg_core::rules::mark_playable_from_exile(g, top, p);
        }
    }
}

/// Haste Magic: a pump with a bonus impulse draw.
struct HasteMagic;

impl CardBehavior for HasteMagic {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                g.pump_until_eot(o, 3, 1);
                g.grant_keywords_until_eot(o, Keywords::HASTE);
            }
        }
        let p = ctx.controller;
        if let Some(&top) = g.library(p).last() {
            g.move_to_zone(top, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, p));
            mtg_core::rules::mark_playable_from_exile(g, top, p);
        }
    }
}

/// Noctis, Prince of Lucis: artifacts climb out of your graveyard for three
/// life apiece, marked to leave for good next time.
struct Noctis;

impl CardBehavior for Noctis {
    fn grave_cast_grant(
        &self,
        g: &Game,
        self_obj: ObjId,
        caster: PlayerId,
        card: ObjId,
    ) -> Option<mtg_core::effect::GraveCastGrant> {
        if g.controller(self_obj) == caster && g.card(card).types.has(TypeSet::ARTIFACT) {
            Some(mtg_core::effect::GraveCastGrant { extra_life: 3, finality: true })
        } else {
            None
        }
    }
}

/// Zell Dincht: an extra land each turn, power with the land count, and the
/// nightly refund.
struct ZellDincht;

impl CardBehavior for ZellDincht {
    fn extra_land_drops(&self, _g: &Game, _self_obj: ObjId) -> u8 {
        1
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if self_obj != other || !g.on_battlefield(self_obj) {
            return (0, 0);
        }
        let lands = g
            .permanents_of(g.controller(self_obj))
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .count() as i16;
        (lands, 0)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EndStep
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EndStep || g.active != ctx.controller {
            return Resolution::Done;
        }
        let any = g
            .permanents_of(ctx.controller)
            .any(|o| g.card(o).types.has(TypeSet::LAND));
        if !any {
            return Resolution::Done;
        }
        // "Return a land you control": mandatory, the controller picks which.
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        g.permanents_of(p)
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .map(Pick::Object)
            .collect()
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
            }
        }
        Resolution::Done
    }
}

// ------------------------------------------------------------- misc sweep 3

/// Ambrosia Whiteheart: flash bird; may bounce another of your permanents on
/// entry; landfall pump.
struct Ambrosia;

impl CardBehavior for Ambrosia {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::YourLandEnters)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::EntersBattlefield => {
                let any = g.permanents_of(ctx.controller).any(|o| o != source);
                if !any {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::YourLandEnters => {
                if g.on_battlefield(source) {
                    g.pump_until_eot(source, 1, 0);
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .permanents_of(p)
            .filter(|&o| o != source)
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "you may"
        picks
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                let owner = g.objects.owner[o.idx()];
                if g.has_flag(o, mtg_core::state::ObjFlags::TOKEN) {
                    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner));
                } else {
                    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
                }
            }
        }
        Resolution::Done
    }
}

/// Deadly Embrace: kill, then profit from the whole turn's carnage.
struct DeadlyEmbrace;

impl CardBehavior for DeadlyEmbrace {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature).opponent()]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::Destroy { what: Scope::Target(0) });
        let n = g.creatures_died_this_turn as u32;
        for _ in 0..n {
            mtg_core::rules::draw_card(g, ctx.controller);
        }
    }
}

/// Namazu Trader: pays in blood and treasure on entry; feeds on your board
/// to peek at fate when it attacks.
struct NamazuTrader;

impl NamazuTrader {
    const SURVEIL_A: u16 = 1;
    const SURVEIL_B_KEPT: u16 = 2;
    const SURVEIL_B_MILLED: u16 = 3;
    const SURVEIL_ORDER: u16 = 4;
}

impl CardBehavior for NamazuTrader {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::Attacks)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::EntersBattlefield => {
                mtg_core::rules::lose_life(g, ctx.controller, 1);
                apply_effect(
                    g,
                    ctx,
                    &Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You },
                );
                Resolution::Done
            }
            TriggerKind::Attacks => {
                let any = g
                    .permanents_of(ctx.controller)
                    .any(|o| o != source && is_creature_or_artifact(g, o));
                if !any {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        if stage == 0 {
            let p = g.controller(source);
            let mut picks: Vec<Pick> = g
                .permanents_of(p)
                .filter(|&o| o != source && is_creature_or_artifact(g, o))
                .map(Pick::Object)
                .collect();
            picks.push(Pick::Decline); // "you may"
            picks
        } else {
            vec![Pick::Index(0), Pick::Index(1)]
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        match stage {
            0 => {
                let Pick::Object(o) = pick else { return Resolution::Done };
                if !g.on_battlefield(o) {
                    return Resolution::Done;
                }
                mtg_core::rules::sacrifice_permanent(g, o);
                // "If you do, surveil 2" — the event happens now, even with
                // an empty library (Matoya still sees it).
                mtg_core::rules::on_scry_or_surveil(g, p);
                if g.library(p).is_empty() {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: p, stage: Self::SURVEIL_A }
            }
            Self::SURVEIL_A => {
                let yard = pick == Pick::Index(1);
                let had_second = g.library(p).len() >= 2;
                if yard {
                    mtg_core::rules::mill_card(g, p);
                }
                if !had_second {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice {
                    player: p,
                    stage: if yard { Self::SURVEIL_B_MILLED } else { Self::SURVEIL_B_KEPT },
                }
            }
            Self::SURVEIL_B_MILLED => {
                if pick == Pick::Index(1) {
                    mtg_core::rules::mill_card(g, p);
                }
                Resolution::Done
            }
            Self::SURVEIL_B_KEPT => {
                let n = g.library(p).len();
                let b = g.library(p)[n - 2];
                if pick == Pick::Index(1) {
                    let owner = g.objects.owner[b.idx()];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: p, stage: Self::SURVEIL_ORDER }
            }
            Self::SURVEIL_ORDER => {
                if pick == Pick::Index(1) {
                    let n = g.library(p).len();
                    let b = g.library(p)[n - 2];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Library, p));
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
}

/// Elixir: bottle the graveyard back into the library, and drink deep.
struct Elixir;

impl CardBehavior for Elixir {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{5}").tap().exile_self_cost()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        let p = ctx.controller;
        let cards: Vec<ObjId> = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .copied()
            .filter(|&o| !g.card(o).types.has(TypeSet::LAND))
            .collect();
        let n = cards.len() as i32;
        for o in &cards {
            g.move_to_zone(*o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Library, p));
        }
        if n > 0 {
            // One shuffle-back is one "cards left your graveyard" event.
            mtg_core::rules::on_left_graveyard(g, p);
        }
        mtg_core::rules::shuffle_library(g, p);
        mtg_core::rules::gain_life(g, p, n);
    }
}

/// Louisoix's Sacrifice: counters abilities as happily as spells; the
/// additional cost is either a legend's life or {2}, which is exactly two
/// modes.
struct LouisoixsSacrifice;

impl CardBehavior for LouisoixsSacrifice {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::SpellOnStack)]
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        if mode == 1 {
            mtg_core::mana::ManaCost::parse("{2}{U}")
        } else {
            None
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["sacrifice a legend", "pay {2}"]
    }
    fn extra_cost_candidates(&self, g: &Game, source: ObjId, mode: u8) -> Option<Vec<ObjId>> {
        if mode != 0 {
            return None;
        }
        let p = g.objects.controller[source.idx()];
        Some(
            g.creatures_of(p)
                .filter(|&o| g.card(o).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY))
                .collect(),
        )
    }
    fn pay_extra_cost(&self, g: &mut Game, _source: ObjId, _mode: u8, obj: ObjId) {
        mtg_core::rules::sacrifice_permanent(g, obj);
    }
    fn mode_target_legal(&self, g: &Game, _source: ObjId, _mode: u8, _idx: usize, t: Target) -> bool {
        match t.object() {
            // Abilities are fine; creature *spells* are not.
            Some(o) => {
                g.has_flag(o, mtg_core::state::ObjFlags::IS_ABILITY)
                    || !g.card(o).types.has(TypeSet::CREATURE)
            }
            None => true,
        }
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if let Some(o) = ctx.target(0).object() {
            mtg_core::rules::counter_stack_object(g, o);
        }
    }
}

/// Golbez, Crystal Collector: artifacts entering grant a peek; a full
/// collection recurs a body and, at eight, bills the opponent for it.
struct Golbez;

impl Golbez {
    fn artifacts(g: &Game, p: PlayerId) -> usize {
        g.permanents_of(p).filter(|&o| g.card(o).types.has(TypeSet::ARTIFACT)).count()
    }
}

impl CardBehavior for Golbez {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YourArtifactEnters | TriggerKind::EndStep)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        // The end-step trigger has an intervening "if you control four or
        // more artifacts" (CR 603.4).
        kind != TriggerKind::EndStep
            || Self::artifacts(g, g.objects.controller[source.idx()]) >= 4
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EndStep {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::EndStep || t.object().map_or(true, |o| is_creature_card(g, o))
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::YourArtifactEnters => {
                if g.library(ctx.controller).is_empty() {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::EndStep => {
                if g.active != ctx.controller || Self::artifacts(g, ctx.controller) < 4 {
                    return Resolution::Done;
                }
                let Some(o) = ctx.target(0).object() else { return Resolution::Done };
                if g.zone_of(o) != ZoneKind::Graveyard {
                    return Resolution::Done;
                }
                let power = g.card(o).power.max(0) as i32;
                let owner = g.objects.owner[o.idx()];
                mtg_core::rules::leave_graveyard(
                    g,
                    o,
                    mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner),
                );
                if Self::artifacts(g, ctx.controller) >= 8 {
                    mtg_core::rules::lose_life(g, ctx.controller.opponent(), power);
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        surveil1_options(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        surveil1_apply(g, ctx.controller, pick);
        Resolution::Done
    }
}

/// Magitek Infantry: stronger in company, and it phones for reinforcements.
struct MagitekInfantry;

impl CardBehavior for MagitekInfantry {
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if self_obj != other || !g.on_battlefield(self_obj) {
            return (0, 0);
        }
        let p = g.controller(self_obj);
        let another = g
            .permanents_of(p)
            .any(|o| o != self_obj && g.card(o).types.has(TypeSet::ARTIFACT));
        if another { (1, 0) } else { (0, 0) }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}{W}")]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if index != 0 {
            return Resolution::Done;
        }
        let any = g
            .library(ctx.controller)
            .iter()
            .any(|&o| set_card_name(g, o) == "Magitek Infantry");
        if !any {
            mtg_core::rules::shuffle_library(g, ctx.controller);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| set_card_name(g, o) == "Magitek Infantry")
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let p = ctx.controller;
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, p));
            g.set_controller(o, p);
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            let ts = g.next_timestamp();
            g.set_obj_timestamp(o, ts);
            mtg_core::rules::on_permanent_entered(g, o);
        }
        mtg_core::rules::shuffle_library(g, ctx.controller);
        Resolution::Done
    }
}

fn set_card_name(g: &Game, o: ObjId) -> &str {
    &g.card(o).name
}

/// Delivery Moogle: fetches a cheap artifact from library *or* graveyard —
/// one pick across both zones, shuffling only if the library was searched.
struct DeliveryMoogle;

impl DeliveryMoogle {
    fn wanted(g: &Game, o: ObjId) -> bool {
        g.card(o).types.has(TypeSet::ARTIFACT) && g.card(o).mana_cost.mana_value() <= 2
    }
}

impl CardBehavior for DeliveryMoogle {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EntersBattlefield {
            return Resolution::Done;
        }
        let p = ctx.controller;
        let any = g.library(p).iter().chain(g.zone(ZoneKind::Graveyard, p).iter())
            .any(|&o| Self::wanted(g, o));
        if !any {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: p, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .chain(g.zone(ZoneKind::Graveyard, p).iter())
            .copied()
            .filter(|&o| Self::wanted(g, o))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let from_library = g.zone_of(o) == ZoneKind::Library;
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
            if from_library {
                mtg_core::rules::shuffle_library(g, ctx.controller);
            }
        }
        Resolution::Done
    }
}

// ---------------------------------------------------------- per-turn state

/// Vivi Ornitier: a once-a-turn burst of {U}/{R} in any split, sized by his
/// power; noncreature spells grow him and singe the opponent.
struct Vivi;

impl CardBehavior for Vivi {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        let x = mtg_core::rules::derived_pt(g, source).0.max(0) as u8;
        // One spec per split of X into {U} and {R}. X = 0 still yields the
        // (0,0) spec — activating for nothing is legal, if pointless.
        (0..=x)
            .map(|u| {
                AbilitySpec::new("")
                    .once_per_turn()
                    .your_turn()
                    .mana_multi(vec![(Color::Blue, u), (Color::Red, x - u)])
            })
            .collect()
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CastNoncreature && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
            mtg_core::rules::lose_life(g, ctx.controller.opponent(), 1);
        }
    }
}

/// G'raha Tia: the Allagan Eye sees each turn's first casualty, once.
struct GrahaTia;

impl CardBehavior for GrahaTia {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::SomethingDied
    }
    fn once_per_turn_trigger(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::SomethingDied
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        if kind != TriggerKind::SomethingDied {
            return true;
        }
        let Some(v) = x else { return false };
        let dead = ObjId(v);
        let ty = g.card(dead).types;
        dead != source
            && g.objects.controller[dead.idx()] == g.objects.controller[source.idx()]
            && (ty.has(TypeSet::CREATURE) || ty.has(TypeSet::ARTIFACT))
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::SomethingDied {
            mtg_core::rules::draw_card(g, ctx.controller);
        }
    }
}

/// Hope Estheim: your end step converts the turn's life gain into opposing
/// mill.
struct HopeEstheim;

impl CardBehavior for HopeEstheim {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EndStep
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EndStep || g.active != ctx.controller {
            return;
        }
        let x = g.players[ctx.controller.idx()].life_gained_this_turn.max(0) as u32;
        if x > 0 {
            mtg_core::rules::mill_cards(g, ctx.controller.opponent(), x);
        }
    }
}

/// Dark Knight's Greatsword: the Equipment chassis, with an equip that costs
/// blood instead of mana and works once a turn.
struct DarkKnightsGreatsword(Equipment);

impl DarkKnightsGreatsword {
    fn new() -> Self {
        DarkKnightsGreatsword(Equipment::job("{0}", (3, 0), "Knight"))
    }
}

impl CardBehavior for DarkKnightsGreatsword {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("")
            .pay_life(3)
            .sorcery()
            .equip()
            .once_per_turn()
            .target(TargetRequirement::new(TargetKind::Creature).yours())]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.0.resolve_activated(g, index, source, ctx)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        self.0.triggers_on(kind)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        self.0.resolve_trigger(g, kind, source, ctx)
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.0.static_pt_bonus(g, self_obj, other)
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        self.0.static_keyword_grant(g, self_obj, other)
    }
    fn granted_subtypes(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Vec<mtg_core::card::SubtypeId> {
        self.0.granted_subtypes(g, self_obj, other)
    }
}

// ------------------------------------------------------------- misc sweep 2

/// Demon Wall: a defender that forgets it is one once it has any counter.
struct DemonWall;

impl CardBehavior for DemonWall {
    fn attacks_despite_defender(&self, g: &Game, self_obj: ObjId) -> bool {
        let i = self_obj.idx();
        g.objects.plus_counters[i] != 0
            || g.objects.stun_counters[i] != 0
            || g.objects.counter_keywords[i] != 0
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{5}{B}")]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 2);
        }
    }
}

/// Sazh Katzroy: a Bird-or-basic tutor on entry; his attack blesses a
/// creature and then doubles its counters.
struct SazhKatzroy;

impl SazhKatzroy {
    fn findable(g: &Game, o: ObjId) -> bool {
        has_subtype(g, o, "Bird")
            || (g.card(o).types.has(TypeSet::LAND)
                && g.card(o).supertypes.has(mtg_core::card::SuperTypes::BASIC))
    }
}

impl CardBehavior for SazhKatzroy {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::Attacks)
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Attacks {
            vec![TargetRequirement::new(TargetKind::Creature)]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::EntersBattlefield => {
                let any = g.library(ctx.controller).iter().any(|&o| Self::findable(g, o));
                if !any {
                    mtg_core::rules::shuffle_library(g, ctx.controller);
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::Attacks => {
                if let Some(o) = ctx.target(0).object() {
                    if g.on_battlefield(o) {
                        // One counter, then "double the number" — which is
                        // putting the current total again, through the
                        // replacement funnel both times.
                        mtg_core::rules::put_plus_counters(g, o, 1);
                        let now = g.objects.plus_counters[o.idx()];
                        if now > 0 {
                            mtg_core::rules::put_plus_counters(g, o, now);
                        }
                    }
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| Self::findable(g, o))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "you may"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
        }
        mtg_core::rules::shuffle_library(g, ctx.controller);
        Resolution::Done
    }
}

/// Ragnarok, Divine Deliverance: a death knell that smites one permanent and
/// raises another. Both targets are required; if either has no legal choice
/// the whole trigger is removed (CR 603.3d), which the all-or-nothing target
/// fallback models exactly.
struct RagnarokDD;

impl CardBehavior for RagnarokDD {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Dies
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Dies {
            vec![
                TargetRequirement::new(TargetKind::Permanent),
                TargetRequirement::new(TargetKind::CardInGraveyard).yours(),
            ]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::Dies || idx != 1 {
            return true;
        }
        t.object().map_or(true, |o| {
            g.card(o).types.is_permanent()
                && !g.card(o).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY)
        })
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Dies {
            return;
        }
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                mtg_core::rules::destroy_permanent(g, o);
            }
        }
        if let Some(o) = ctx.target(1).object() {
            if g.zone_of(o) == ZoneKind::Graveyard {
                let p = ctx.controller;
                mtg_core::rules::leave_graveyard(
                    g,
                    o,
                    mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, p),
                );
                g.set_controller(o, p);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                mtg_core::rules::on_permanent_entered(g, o);
            }
        }
    }
}

/// Reach the Horizon: up to two basic/Town cards with different names, onto
/// the battlefield tapped. The first pick is remembered in the spell's x so
/// the second can insist on a different name.
struct ReachTheHorizon;

impl ReachTheHorizon {
    fn findable(g: &Game, o: ObjId) -> bool {
        g.card(o).supertypes.has(mtg_core::card::SuperTypes::BASIC) || has_subtype(g, o, "Town")
    }
    fn deploy(g: &mut Game, o: ObjId, p: PlayerId) {
        g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, p));
        g.set_controller(o, p);
        g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(o, ts);
        mtg_core::rules::on_permanent_entered(g, o);
    }
}

impl CardBehavior for ReachTheHorizon {
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let any = g.library(ctx.controller).iter().any(|&o| Self::findable(g, o));
        if !any {
            mtg_core::rules::shuffle_library(g, ctx.controller);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let first: Option<mtg_core::ids::CardId> = if stage == 1 {
            let v = g.objects.x_value[source.idx()];
            if v > 0 { Some(v - 1) } else { None }
        } else {
            None
        };
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| Self::findable(g, o))
            .filter(|&o| first.map_or(true, |f| g.objects.card[o.idx()] != f))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        match pick {
            Pick::Object(o) => {
                let card = g.objects.card[o.idx()];
                Self::deploy(g, o, ctx.controller);
                if stage == 0 {
                    // Remember the first find's card so the second differs.
                    g.set_x_value(ctx.source, card + 1);
                    let more = g
                        .library(ctx.controller)
                        .iter()
                        .any(|&x| Self::findable(g, x) && g.objects.card[x.idx()] != card);
                    if more {
                        return Resolution::NeedsChoice { player: ctx.controller, stage: 1 };
                    }
                }
                mtg_core::rules::shuffle_library(g, ctx.controller);
                Resolution::Done
            }
            _ => {
                mtg_core::rules::shuffle_library(g, ctx.controller);
                Resolution::Done
            }
        }
    }
}

/// Swallowed by Leviathan: surveil 2, then the chosen spell drowns unless
/// its controller pays {1} per card in your graveyard — counted after the
/// surveil, which is the point of the card.
struct SwallowedByLeviathan;

impl SwallowedByLeviathan {
    const RANSOM: u16 = 10;
    fn ransom_payments(g: &Game, payer: PlayerId, n: u32) -> Vec<mtg_core::mana::Payment> {
        let options = mtg_core::movegen::mana_options(g, payer);
        let mut cost = mtg_core::mana::ManaCost::FREE;
        cost.generic = n.min(u8::MAX as u32) as u8;
        mtg_core::mana::ManaSolver::payments(&options, &cost, 4)
    }
    fn ransom_amount(g: &Game, caster: PlayerId) -> u32 {
        g.zone(ZoneKind::Graveyard, caster).len() as u32
    }
    fn settle_ransom(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(spell) = ctx.target(0).object() else { return Resolution::Done };
        if g.zone_of(spell) != ZoneKind::Stack || g.card(spell).cant_be_countered {
            return Resolution::Done;
        }
        let n = Self::ransom_amount(g, ctx.controller);
        if n == 0 {
            // Paying {0} is trivially chosen: the spell survives.
            return Resolution::Done;
        }
        let payer = g.controller(spell);
        if Self::ransom_payments(g, payer, n).is_empty() {
            mtg_core::rules::counter_stack_object(g, spell);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: payer, stage: Self::RANSOM }
    }
}

impl CardBehavior for SwallowedByLeviathan {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::SpellOnStack)]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(spell) = ctx.target(0).object() else { return Resolution::Done };
        if g.zone_of(spell) != ZoneKind::Stack {
            return Resolution::Done; // sole target illegal: whole spell fizzles
        }
        if g.library(ctx.controller).is_empty() {
            return self.settle_ransom(g, ctx);
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        if stage == Self::RANSOM {
            let Some(spell) = g.stack_targets(source).first().and_then(|t| t.object()) else {
                return vec![Pick::Decline];
            };
            let payer = g.controller(spell);
            let n = Self::ransom_amount(g, g.controller(source));
            let k = Self::ransom_payments(g, payer, n).len();
            let mut picks: Vec<Pick> = (0..k.min(u8::MAX as usize) as u8).map(Pick::Index).collect();
            picks.push(Pick::Decline);
            picks
        } else {
            // Surveil stages: binary keep/yard (and order) picks.
            vec![Pick::Index(0), Pick::Index(1)]
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        if stage == Self::RANSOM {
            let Some(spell) = ctx.target(0).object() else { return Resolution::Done };
            match pick {
                Pick::Decline => mtg_core::rules::counter_stack_object(g, spell),
                Pick::Index(i) => {
                    let payer = g.controller(spell);
                    let n = Self::ransom_amount(g, p);
                    let payments = Self::ransom_payments(g, payer, n);
                    if let Some(payment) = payments.get(i as usize) {
                        let mut pool = g.players[payer.idx()].pool;
                        mtg_core::movegen::pay_taps(g, payment, &mut pool);
                        let mut cost = mtg_core::mana::ManaCost::FREE;
                        cost.generic = n.min(u8::MAX as u32) as u8;
                        let paid = pool.try_spend(&cost);
                        debug_assert!(paid, "offered an unpayable Leviathan ransom");
                        g.set_pool(payer, pool);
                    }
                }
                Pick::Object(_) => {}
            }
            return Resolution::Done;
        }
        // Surveil 2 as in Valkyrie: stages 0-3.
        let yard = pick == Pick::Index(1);
        match stage {
            0 => {
                let had_second = g.library(p).len() >= 2;
                if yard {
                    mtg_core::rules::mill_card(g, p);
                }
                if !had_second {
                    return self.settle_ransom(g, ctx);
                }
                Resolution::NeedsChoice { player: p, stage: if yard { 2 } else { 1 } }
            }
            2 => {
                if yard {
                    mtg_core::rules::mill_card(g, p);
                }
                self.settle_ransom(g, ctx)
            }
            1 => {
                let n = g.library(p).len();
                let b = g.library(p)[n - 2];
                if yard {
                    let owner = g.objects.owner[b.idx()];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                    return self.settle_ransom(g, ctx);
                }
                Resolution::NeedsChoice { player: p, stage: 3 }
            }
            3 => {
                if yard {
                    let n = g.library(p).len();
                    let b = g.library(p)[n - 2];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Library, p));
                }
                self.settle_ransom(g, ctx)
            }
            _ => Resolution::Done,
        }
    }
}

/// Judge Magister Gabranth: another of yours dying feeds him.
struct Gabranth;

impl CardBehavior for Gabranth {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::SomethingDied
    }
    fn trigger_fires(&self, g: &Game, kind: TriggerKind, _instance: u8, _source: ObjId, x: Option<u16>) -> bool {
        if kind != TriggerKind::SomethingDied {
            return true;
        }
        let Some(v) = x else { return false };
        // Only the type is checkable here (the hook has no source); the
        // "another ... you control" half is re-checked at resolution.
        let ty = g.card(ObjId(v)).types;
        ty.has(TypeSet::CREATURE) || ty.has(TypeSet::ARTIFACT)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::SomethingDied || !g.on_battlefield(source) {
            return;
        }
        let dead = ObjId(ctx.x as u16);
        // "Another creature or artifact YOU control": re-checked here with
        // the dead object's last-known controller.
        if dead == source || g.objects.controller[dead.idx()] != ctx.controller {
            return;
        }
        let ty = g.card(dead).types;
        if ty.has(TypeSet::CREATURE) || ty.has(TypeSet::ARTIFACT) {
            mtg_core::rules::put_plus_counters(g, source, 1);
        }
    }
}

/// Sahagin: a big-spell payoff — a counter and unblockability for the turn.
struct Sahagin;

impl CardBehavior for Sahagin {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn trigger_fires(&self, _g: &Game, kind: TriggerKind, _instance: u8, _source: ObjId, x: Option<u16>) -> bool {
        kind != TriggerKind::CastNoncreature || x.unwrap_or(0) >= 4
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CastNoncreature && ctx.x >= 4 && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
            g.grant_keywords_until_eot(source, Keywords::UNBLOCKABLE);
        }
    }
}

// ---------------------------------------------------------------- flashback

/// A flashback card whose front side is plain script: targets + effects,
/// castable again from the graveyard for the flashback cost.
struct Flashbacked {
    fb: &'static str,
    script: SpellScript,
}

impl CardBehavior for Flashbacked {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse(self.fb)
    }
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        self.script.targets.clone()
    }
    fn script(&self) -> Option<&SpellScript> {
        Some(&self.script)
    }
}

/// Auron's Inspiration: attackers get +2/+0; flashback {2}{W}{W}.
struct AuronsInspiration;

impl CardBehavior for AuronsInspiration {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{2}{W}{W}")
    }
    fn resolve(&self, g: &mut Game, _ctx: &ResolveCtx) {
        let attackers: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING))
            .collect();
        for a in attackers {
            g.pump_until_eot(a, 2, 0);
        }
    }
}

/// Laughing Mad: "as an additional cost ..., discard a card" — the discard is
/// chosen and paid at cast time, from hand or from the grave alike.
struct LaughingMad;

impl CardBehavior for LaughingMad {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{3}{R}")
    }
    // A single "mode" so the modal branch's extra-cost machinery applies.
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        1
    }
    fn extra_cost_candidates(&self, g: &Game, source: ObjId, _mode: u8) -> Option<Vec<ObjId>> {
        let p = g.objects.controller[source.idx()];
        Some(g.hand(p).iter().copied().filter(|&o| o != source).collect())
    }
    fn pay_extra_cost(&self, g: &mut Game, _source: ObjId, _mode: u8, obj: ObjId) {
        discard(g, obj);
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::DrawCards { count: 2, who: Scope::You });
    }
}

/// Dreams of Laguna: surveil 1, then draw; flashback {3}{U}.
struct DreamsOfLaguna;

impl CardBehavior for DreamsOfLaguna {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{3}{U}")
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        if g.library(ctx.controller).is_empty() {
            mtg_core::rules::draw_card(g, ctx.controller);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        surveil1_options(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        surveil1_apply(g, ctx.controller, pick);
        mtg_core::rules::draw_card(g, ctx.controller);
        Resolution::Done
    }
}

/// Resentful Revelation: top three — one to hand, the rest to the graveyard;
/// flashback {6}{B}.
struct ResentfulRevelation;

impl ResentfulRevelation {
    fn top3(g: &Game, p: PlayerId) -> Vec<ObjId> {
        let lib = g.library(p);
        lib.iter().rev().take(3).copied().collect()
    }
}

impl CardBehavior for ResentfulRevelation {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{6}{B}")
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        if g.library(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        Self::top3(g, g.controller(source)).into_iter().map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let looked = Self::top3(g, ctx.controller);
        if let Pick::Object(chosen) = pick {
            for o in looked {
                let owner = g.objects.owner[o.idx()];
                let zone = if o == chosen { ZoneKind::Hand } else { ZoneKind::Graveyard };
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(zone, owner));
            }
        }
        Resolution::Done
    }
}

/// Retrieve the Esper: a Robot, beefier from the grave; flashback {5}{U}.
struct RetrieveTheEsper;

impl CardBehavior for RetrieveTheEsper {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{5}{U}")
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(card) = g.db.find_by_name("Robot") else { return };
        let t = g.create_object(
            card,
            ctx.controller,
            mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, ctx.controller),
            true,
        );
        g.add_flag(t, mtg_core::state::ObjFlags::SUMMONING_SICK);
        if g.has_flag(ctx.source, mtg_core::state::ObjFlags::FLASHBACK) {
            mtg_core::rules::put_plus_counters(g, t, 2);
        }
        mtg_core::rules::on_permanent_entered(g, t);
    }
}

/// Call the Mountain Chocobo: Mountain tutor plus the landfall Bird;
/// flashback {5}{R}.
struct CallTheMountainChocobo;

impl CallTheMountainChocobo {
    fn bird(g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Bird", count: 1, who: Scope::You });
    }
}

impl CardBehavior for CallTheMountainChocobo {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{5}{R}")
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let any = g
            .library(ctx.controller)
            .iter()
            .any(|&o| has_subtype(g, o, "Mountain"));
        if !any {
            mtg_core::rules::shuffle_library(g, ctx.controller);
            Self::bird(g, ctx);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| has_subtype(g, o, "Mountain"))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
        }
        mtg_core::rules::shuffle_library(g, ctx.controller);
        Self::bird(g, ctx);
        Resolution::Done
    }
}

/// The Final Days: two tapped Horrors — or a graveyard's worth of them when
/// cast via flashback ({4}{B}{B}).
struct TheFinalDays;

impl CardBehavior for TheFinalDays {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{4}{B}{B}")
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let n = if g.has_flag(ctx.source, mtg_core::state::ObjFlags::FLASHBACK) {
            g.zone(ZoneKind::Graveyard, ctx.controller)
                .iter()
                .filter(|&&o| is_creature_card(g, o))
                .count()
        } else {
            2
        };
        let Some(card) = g.db.find_by_name("Horror") else { return };
        for _ in 0..n {
            let t = g.create_object(
                card,
                ctx.controller,
                mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, ctx.controller),
                true,
            );
            g.add_flag(t, mtg_core::state::ObjFlags::SUMMONING_SICK);
            g.add_flag(t, mtg_core::state::ObjFlags::TAPPED);
            mtg_core::rules::on_permanent_entered(g, t);
        }
    }
}

/// Nibelheim Aflame: your creature torches every other creature; from the
/// grave, you also burn your hand for four. Flashback {5}{R}{R}.
struct NibelheimAflame;

impl CardBehavior for NibelheimAflame {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{5}{R}{R}")
    }
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature).yours()]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if let Some(torch) = ctx.target(0).object() {
            if g.on_battlefield(torch) {
                let (power, _) = mtg_core::rules::derived_pt(g, torch);
                if power > 0 {
                    let k = mtg_core::rules::derived_keywords(g, torch);
                    let others: Vec<ObjId> = g
                        .battlefield()
                        .iter()
                        .copied()
                        .filter(|&o| o != torch && g.is_creature(o))
                        .collect();
                    let mut dealt = 0i32;
                    for o in others {
                        g.add_damage(o, power as u16);
                        dealt += power as i32;
                        if k.has(Keywords::DEATHTOUCH) {
                            g.add_flag(o, mtg_core::state::ObjFlags::DEALT_DEATHTOUCH);
                        }
                    }
                    if k.has(Keywords::LIFELINK) && dealt > 0 {
                        mtg_core::rules::gain_life(g, ctx.controller, dealt);
                    }
                }
            }
        }
        if g.has_flag(ctx.source, mtg_core::state::ObjFlags::FLASHBACK) {
            let hand: Vec<ObjId> = g.hand(ctx.controller).to_vec();
            for o in hand {
                discard(g, o);
            }
            for _ in 0..4 {
                mtg_core::rules::draw_card(g, ctx.controller);
            }
        }
    }
}

/// From Father to Son: Vehicle tutor to hand — to the battlefield when cast
/// from the grave. Flashback {4}{W}{W}{W}.
struct FromFatherToSon;

impl CardBehavior for FromFatherToSon {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{4}{W}{W}{W}")
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let any = g.library(ctx.controller).iter().any(|&o| has_subtype(g, o, "Vehicle"));
        if !any {
            mtg_core::rules::shuffle_library(g, ctx.controller);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| has_subtype(g, o, "Vehicle"))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let owner = g.objects.owner[o.idx()];
            if g.has_flag(ctx.source, mtg_core::state::ObjFlags::FLASHBACK) {
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, owner));
                g.set_controller(o, ctx.controller);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                mtg_core::rules::on_permanent_entered(g, o);
            } else {
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
            }
        }
        mtg_core::rules::shuffle_library(g, ctx.controller);
        Resolution::Done
    }
}

/// Sorceress's Schemes: recover an instant/sorcery from your graveyard, or a
/// flashback-exiled card you own; either way it pays you back a red mana.
/// Flashback {4}{R}.
struct SorceresssSchemes;

impl SorceresssSchemes {
    fn instant_or_sorcery(g: &Game, o: ObjId) -> bool {
        let ty = g.card(o).types;
        ty.has(TypeSet::INSTANT) || ty.has(TypeSet::SORCERY)
    }
}

impl CardBehavior for SorceresssSchemes {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{4}{R}")
    }
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode == 0 {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours()]
        } else {
            vec![TargetRequirement::new(TargetKind::CardInExile)]
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["from the graveyard", "from exile"]
    }
    fn mode_target_legal(&self, g: &Game, source: ObjId, mode: u8, _idx: usize, t: Target) -> bool {
        let Some(o) = t.object() else { return true };
        if !Self::instant_or_sorcery(g, o) {
            return false;
        }
        if mode == 1 {
            // "exiled card with flashback you own"
            g.has_flag(o, mtg_core::state::ObjFlags::FLASHBACK)
                && g.objects.owner[o.idx()] == g.objects.controller[source.idx()]
        } else {
            true
        }
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        if let Some(o) = ctx.target(0).object() {
            let expected = if g.spell_mode(ctx.source) == 0 {
                ZoneKind::Graveyard
            } else {
                ZoneKind::Exile
            };
            if g.zone_of(o) == expected {
                let owner = g.objects.owner[o.idx()];
                // The card in hand is just a card again; the flashback mark
                // must not follow it (it would split hand classes).
                g.clear_flag(o, mtg_core::state::ObjFlags::FLASHBACK);
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
            }
        }
        let mut pool = g.players[ctx.controller.idx()].pool;
        pool.add(Color::Red, 1);
        g.set_pool(ctx.controller, pool);
    }
}

/// Random Encounter: shuffle, mill four, deploy the milled creatures with
/// haste, and hand them back at the next end step. Flashback {6}{R}{R}.
struct RandomEncounter;

impl CardBehavior for RandomEncounter {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{6}{R}{R}")
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let p = ctx.controller;
        mtg_core::rules::shuffle_library(g, p);
        // "Milled this way" is whatever actually lands in the graveyard,
        // which stays correct under mill-replacements.
        let before: Vec<ObjId> = g.zone(ZoneKind::Graveyard, p).to_vec();
        mtg_core::rules::mill_cards(g, p, 4);
        let milled: Vec<ObjId> = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .copied()
            .filter(|o| !before.contains(o))
            .collect();
        for o in milled {
            if !is_creature_card(g, o) {
                continue;
            }
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, p));
            g.set_controller(o, p);
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            g.add_flag(o, mtg_core::state::ObjFlags::RETURN_AT_END_STEP);
            g.grant_keywords_until_eot(o, Keywords::HASTE);
            let ts = g.next_timestamp();
            g.set_obj_timestamp(o, ts);
            mtg_core::rules::on_permanent_entered(g, o);
        }
    }
}

/// Fire Magic: Tiered sweeper — 1, 2, or 3 damage to each creature.
struct FireMagic;

impl CardBehavior for FireMagic {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        3
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse(match mode {
            0 => "{R}",
            1 => "{2}{R}",
            _ => "{5}{R}",
        })
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Fire", "Fira", "Firaga"]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let amount = 1 + g.spell_mode(ctx.source) as i32;
        apply_effect(g, ctx, &Effect::DealDamage { amount, to: Scope::AllCreatures });
    }
}

/// Tifa's Limit Break: pump, double, or triple — the multiplier reads the
/// creature's stats as they are on resolution.
struct TifasLimitBreak;

impl CardBehavior for TifasLimitBreak {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        3
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse(match mode {
            0 => "{G}",
            1 => "{2}{G}",
            _ => "{6}{G}{G}",
        })
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Somersault", "Meteor Strikes", "Final Heaven"]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(o) = ctx.target(0).object() else { return };
        if !g.on_battlefield(o) {
            return;
        }
        match g.spell_mode(ctx.source) {
            0 => g.pump_until_eot(o, 2, 2),
            m => {
                // Doubling adds the current values once; tripling twice.
                let (p, t) = mtg_core::rules::derived_pt(g, o);
                let times = m as i16;
                g.pump_until_eot(o, p * times, t * times);
            }
        }
    }
}

/// Restoration Magic: hexproof + indestructible, scaling from one permanent
/// to your whole board.
struct RestorationMagic;

impl CardBehavior for RestorationMagic {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        3
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode <= 1 {
            vec![TargetRequirement::new(TargetKind::Permanent)]
        } else {
            Vec::new()
        }
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse(match mode {
            0 => "{W}",
            1 => "{1}{W}",
            _ => "{3}{W}{W}",
        })
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Cure", "Cura", "Curaga"]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let ward = Keywords::HEXPROOF.union(Keywords::INDESTRUCTIBLE);
        match g.spell_mode(ctx.source) {
            2 => {
                let mine: Vec<ObjId> = g.permanents_of(ctx.controller).collect();
                for o in mine {
                    g.grant_keywords_until_eot(o, ward);
                }
                mtg_core::rules::gain_life(g, ctx.controller, 6);
            }
            m => {
                if let Some(o) = ctx.target(0).object() {
                    if g.on_battlefield(o) {
                        g.grant_keywords_until_eot(o, ward);
                    } else if m == 0 {
                        return; // sole target gone: whole spell fizzles
                    }
                }
                if m == 1 {
                    mtg_core::rules::gain_life(g, ctx.controller, 3);
                }
            }
        }
    }
}

/// Battle Menu: the classic four-command window.
struct BattleMenu;

impl CardBehavior for BattleMenu {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        4
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode == 1 || mode == 2 {
            vec![TargetRequirement::new(TargetKind::Creature)]
        } else {
            Vec::new()
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Attack", "Ability", "Magic", "Item"]
    }
    fn mode_target_legal(&self, g: &Game, _source: ObjId, mode: u8, _idx: usize, t: Target) -> bool {
        match (mode, t.object()) {
            // "Destroy target creature with power 4 or greater."
            (2, Some(o)) => mtg_core::rules::derived_pt(g, o).0 >= 4,
            _ => true,
        }
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        match g.spell_mode(ctx.source) {
            0 => apply_effect(g, ctx, &Effect::CreateToken { card_name: "Knight", count: 1, who: Scope::You }),
            1 => apply_effect(g, ctx, &Effect::PumpUntilEndOfTurn { power: 0, toughness: 4, what: Scope::Target(0) }),
            2 => apply_effect(g, ctx, &Effect::Destroy { what: Scope::Target(0) }),
            _ => mtg_core::rules::gain_life(g, ctx.controller, 4),
        }
    }
}

/// Ice Magic: bounce, or the owner banishes it to top-or-bottom (their
/// pick), or shuffle it away entirely.
struct IceMagic;

impl CardBehavior for IceMagic {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        3
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse(match mode {
            0 => "{1}{U}",
            1 => "{3}{U}",
            _ => "{6}{U}{U}",
        })
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["Blizzard", "Blizzara", "Blizzaga"]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(o) = ctx.target(0).object() else { return Resolution::Done };
        if !g.on_battlefield(o) {
            return Resolution::Done;
        }
        let owner = g.objects.owner[o.idx()];
        match g.spell_mode(ctx.source) {
            0 => {
                apply_effect(g, ctx, &Effect::ReturnToHand { what: Scope::Target(0) });
                Resolution::Done
            }
            1 => {
                if g.has_flag(o, mtg_core::state::ObjFlags::TOKEN) {
                    // A token in a library is nothing; it just ceases.
                    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner));
                    return Resolution::Done;
                }
                // Top or bottom is the owner's pick.
                Resolution::NeedsChoice { player: owner, stage: 0 }
            }
            _ => {
                if g.has_flag(o, mtg_core::state::ObjFlags::TOKEN) {
                    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner));
                } else {
                    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Library, owner));
                    mtg_core::rules::shuffle_library(g, owner);
                }
                Resolution::Done
            }
        }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Index(0), Pick::Index(1)] // top, bottom
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                let owner = g.objects.owner[o.idx()];
                let lib = mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Library, owner);
                if pick == Pick::Index(1) {
                    g.move_to_zone_bottom(o, lib);
                } else {
                    g.move_to_zone(o, lib);
                }
            }
        }
        Resolution::Done
    }
}

/// Poison the Waters: a small sweep, or a targeted rip from the hand — the
/// caster picks the card (hands are open information to this engine).
struct PoisonTheWaters;

impl CardBehavior for PoisonTheWaters {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        2
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        if mode == 1 {
            vec![TargetRequirement::new(TargetKind::Player)]
        } else {
            Vec::new()
        }
    }
    fn mode_labels(&self) -> &'static [&'static str] {
        &["-1/-1 sweep", "rip a card"]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        if g.spell_mode(ctx.source) == 0 {
            apply_effect(
                g,
                ctx,
                &Effect::PumpUntilEndOfTurn { power: -1, toughness: -1, what: Scope::AllCreatures },
            );
            return Resolution::Done;
        }
        let Some(victim) = ctx.target(0).player() else { return Resolution::Done };
        let has_pick = g
            .hand(victim)
            .iter()
            .any(|&o| is_creature_or_artifact_card(g, o));
        if !has_pick {
            return Resolution::Done; // revealed an empty menu
        }
        // "You choose": the caster picks.
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let victim = g
            .stack_targets(source)
            .first()
            .and_then(|t| t.player())
            .unwrap_or_else(|| g.controller(source).opponent());
        g.hand(victim)
            .iter()
            .copied()
            .filter(|&o| is_creature_or_artifact_card(g, o))
            .map(Pick::Object)
            .collect()
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        Resolution::Done
    }
}

fn is_creature_or_artifact_card(g: &Game, o: ObjId) -> bool {
    let ty = g.card(o).types;
    ty.has(TypeSet::CREATURE) || ty.has(TypeSet::ARTIFACT)
}

/// Phoenix Down: a modal *activated* ability. "Choose one" at activation is
/// exactly two ability indices with identical costs — choosing the index is
/// choosing the mode, made at activation time as CR 601.2b requires.
struct PhoenixDown;

fn phoenix_down_returnable(g: &Game, o: ObjId) -> bool {
    is_creature_card(g, o) && g.card(o).mana_cost.mana_value() <= 4
}

fn is_skeleton_spirit_or_zombie(g: &Game, o: ObjId) -> bool {
    g.card(o).types.has(TypeSet::CREATURE)
        && (has_subtype(g, o, "Skeleton")
            || has_subtype(g, o, "Spirit")
            || has_subtype(g, o, "Zombie"))
}

impl CardBehavior for PhoenixDown {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![
            AbilitySpec::new("{1}{W}").tap().exile_self_cost().target_filtered(
                TargetRequirement::new(TargetKind::CardInGraveyard).yours(),
                |g, _src, o| phoenix_down_returnable(g, o),
            ),
            AbilitySpec::new("{1}{W}").tap().exile_self_cost().target_filtered(
                TargetRequirement::new(TargetKind::Creature),
                |g, _src, o| is_skeleton_spirit_or_zombie(g, o),
            ),
        ]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        let Some(o) = ctx.target(0).object() else { return };
        match index {
            0 => {
                if g.zone_of(o) != mtg_core::ids::ZoneKind::Graveyard {
                    return; // left the graveyard before resolution; fizzle
                }
                let owner = g.objects.owner[o.idx()];
                mtg_core::rules::leave_graveyard(
                    g,
                    o,
                    mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, owner),
                );
                g.set_controller(o, ctx.controller);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED); // "tapped"
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                mtg_core::rules::on_permanent_entered(g, o);
            }
            _ => {
                if g.on_battlefield(o) {
                    let owner = g.objects.owner[o.idx()];
                    g.move_to_zone(
                        o,
                        mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Exile, owner),
                    );
                }
            }
        }
    }
}

/// Coliseum Behemoth: ETB "choose one — destroy target artifact or
/// enchantment; or draw a card."
///
/// Modeled as one *optional* trigger target: declining the target IS choosing
/// the draw mode. The two choice sets are identical, and the decision is made
/// as the trigger goes on the stack (CR 603.3c-d), so responders know the
/// mode — exactly the real timing.
struct ColiseumBehemoth;

impl CardBehavior for ColiseumBehemoth {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::ArtifactOrEnchantment).optional()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        match ctx.target(0).object() {
            // Destroy mode. A removed-in-response target means the trigger
            // does nothing — it does not fall back to drawing.
            Some(o) => {
                if g.on_battlefield(o) {
                    mtg_core::rules::destroy_permanent(g, o);
                }
            }
            None => mtg_core::rules::draw_card(g, ctx.controller),
        }
    }
}

/// What happens when the equipped creature attacks.
enum AttackRider {
    None,
    GainLife(i32),
    /// "untap target attacking creature" (Sage's Nouliths).
    UntapTargetAttacker,
    /// "destroy target creature an opponent controls" (Ultima Weapon).
    DestroyTargetOppCreature,
}

/// A generic Equipment: equip cost, static grants to the equipped creature,
/// and the FIN riders that recur across the Job cycle.
struct Equipment {
    equip: &'static str,
    pt: (i16, i16),
    grants: Keywords,
    /// "During your turn, equipped creature has ..." (Dragoon's Lance).
    grants_your_turn: Keywords,
    /// "... is a <class> in addition to its other types."
    grants_subtype: Option<&'static str>,
    /// Job select: enters with a Hero token and attaches to it.
    job_select: bool,
    /// "+P/+T for each artifact you control" (Machinist's Arsenal).
    pt_per_your_artifact: (i16, i16),
    /// "Whenever you cast a noncreature spell, this creature gets +P/+0 until
    /// end of turn" granted to the equipped creature (Red Mage's Rapier).
    cast_pump: (i16, i16),
    /// "...this creature deals N damage to each opponent" (Black Mage's Rod).
    cast_ping: i32,
    attack: AttackRider,
}

impl Equipment {
    fn job(equip: &'static str, pt: (i16, i16), subtype: &'static str) -> Self {
        Equipment {
            equip,
            pt,
            grants: Keywords::EMPTY,
            grants_your_turn: Keywords::EMPTY,
            grants_subtype: Some(subtype),
            job_select: true,
            pt_per_your_artifact: (0, 0),
            cast_pump: (0, 0),
            cast_ping: 0,
            attack: AttackRider::None,
        }
    }
    fn plain(equip: &'static str, pt: (i16, i16)) -> Self {
        Equipment {
            equip,
            pt,
            grants: Keywords::EMPTY,
            grants_your_turn: Keywords::EMPTY,
            grants_subtype: None,
            job_select: false,
            pt_per_your_artifact: (0, 0),
            cast_pump: (0, 0),
            cast_ping: 0,
            attack: AttackRider::None,
        }
    }
    fn equipped_to(&self, g: &Game, self_obj: ObjId) -> Option<ObjId> {
        let to = g.objects.attached_to[self_obj.idx()];
        (to.is_some() && g.on_battlefield(self_obj)).then_some(to)
    }
}

impl CardBehavior for Equipment {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        let mut spec = AbilitySpec::new(self.equip)
            .sorcery()
            .equip()
            .target(TargetRequirement::new(TargetKind::Creature).yours());
        // Firion's loaner rider: "This Equipment's equip abilities cost {2}
        // less to activate" — carried on the object, honored at the source.
        if g.has_flag(source, mtg_core::state::ObjFlags::EQUIP_DISCOUNT) {
            spec.mana.generic = spec.mana.generic.saturating_sub(2);
        }
        vec![spec]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        if index != 0 || !g.on_battlefield(source) {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) {
                g.set_attached_to(source, t);
            }
        }
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        match kind {
            TriggerKind::EntersBattlefield => self.job_select,
            TriggerKind::CastNoncreature => self.cast_pump != (0, 0) || self.cast_ping > 0,
            TriggerKind::Attacks => !matches!(self.attack, AttackRider::None),
            _ => false,
        }
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        match (kind, &self.attack) {
            (TriggerKind::Attacks, AttackRider::UntapTargetAttacker) => {
                vec![TargetRequirement::new(TargetKind::Creature)]
            }
            (TriggerKind::Attacks, AttackRider::DestroyTargetOppCreature) => {
                vec![TargetRequirement::new(TargetKind::Creature).opponent()]
            }
            _ => Vec::new(),
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield if self.job_select => {
                let Some(hero_card) = g.db.find_by_name("Hero") else { return };
                let hero = g.create_object(
                    hero_card,
                    ctx.controller,
                    mtg_core::ids::ZoneKey::new(
                        mtg_core::ids::ZoneKind::Battlefield,
                        ctx.controller,
                    ),
                    true,
                );
                g.add_flag(hero, mtg_core::state::ObjFlags::SUMMONING_SICK);
                if g.on_battlefield(source) {
                    g.set_attached_to(source, hero);
                }
            }
            TriggerKind::CastNoncreature => {
                if let Some(creature) = self.equipped_to(g, source) {
                    if self.cast_pump != (0, 0) {
                        g.pump_until_eot(creature, self.cast_pump.0, self.cast_pump.1);
                    }
                    if self.cast_ping > 0 {
                        apply_effect(
                            g,
                            ctx,
                            &Effect::DealDamage { amount: self.cast_ping, to: Scope::Opponent },
                        );
                    }
                }
            }
            TriggerKind::Attacks => match self.attack {
                AttackRider::GainLife(n) => g.gain_life(ctx.controller, n),
                AttackRider::UntapTargetAttacker | AttackRider::DestroyTargetOppCreature => {
                    if let Some(t) = ctx.target(0).object() {
                        if g.on_battlefield(t) {
                            match self.attack {
                                AttackRider::UntapTargetAttacker => {
                                    g.clear_flag(t, mtg_core::state::ObjFlags::TAPPED)
                                }
                                _ => mtg_core::rules::destroy_permanent(g, t),
                            }
                        }
                    }
                }
                AttackRider::None => {}
            },
            _ => {}
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if self.equipped_to(g, self_obj) != Some(other) {
            return (0, 0);
        }
        let mut bonus = self.pt;
        if self.pt_per_your_artifact != (0, 0) {
            let n = count_of(g, g.controller(self_obj), |g, o| {
                g.card(o).types.has(TypeSet::ARTIFACT)
            }) as i16;
            bonus.0 += self.pt_per_your_artifact.0 * n;
            bonus.1 += self.pt_per_your_artifact.1 * n;
        }
        bonus
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if self.equipped_to(g, self_obj) != Some(other) {
            return Keywords::EMPTY;
        }
        let mut k = self.grants;
        if g.active == g.controller(self_obj) {
            k = k.union(self.grants_your_turn);
        }
        k
    }
    fn granted_subtypes(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Vec<mtg_core::card::SubtypeId> {
        if self.equipped_to(g, self_obj) != Some(other) {
            return Vec::new();
        }
        self.grants_subtype
            .and_then(|n| g.db.find_subtype(n))
            .into_iter()
            .collect()
    }
}

enum LandfallKind {
    CounterSelf,
    PingOpponents,
}

/// Landfall watchers.
struct Landfall(LandfallKind);

impl CardBehavior for Landfall {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourLandEnters
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::YourLandEnters {
            return;
        }
        match self.0 {
            LandfallKind::CounterSelf => {
                if g.on_battlefield(source) {
                    mtg_core::rules::put_plus_counters(g, source, 1);
                }
            }
            LandfallKind::PingOpponents => {
                apply_effect(g, ctx, &Effect::DealDamage { amount: 1, to: Scope::Opponent });
            }
        }
    }
}

/// Loporrit Scout: another creature of yours entering pumps it for the turn.
struct LoporritScout;

impl CardBehavior for LoporritScout {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::OtherCreatureEnters
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        if kind == TriggerKind::OtherCreatureEnters && g.on_battlefield(source) {
            g.pump_until_eot(source, 1, 1);
        }
    }
}

/// Minwu: life gain puts a counter on each of your Clerics.
struct Minwu;

impl CardBehavior for Minwu {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YouGainLife
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::YouGainLife {
            return;
        }
        let clerics: Vec<ObjId> = g
            .permanents_of(ctx.controller)
            .filter(|&o| g.card(o).types.has(TypeSet::CREATURE) && has_subtype(g, o, "Cleric"))
            .collect();
        for c in clerics {
            mtg_core::rules::put_plus_counters(g, c, 1);
        }
    }
}

/// Excalibur II: charge counters from life gain; equipped gets +1/+1 each.
/// Charge counters are stored in the object's counter column — the equipment
/// is not a creature, so the column has no other meaning for it.
struct ExcaliburII;

impl CardBehavior for ExcaliburII {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        Equipment::plain("{3}", (0, 0)).abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        Equipment::plain("{3}", (0, 0)).resolve_activated(g, index, source, ctx);
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YouGainLife
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        if kind == TriggerKind::YouGainLife && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        let attached = g.objects.attached_to[self_obj.idx()];
        if attached == other && g.on_battlefield(self_obj) {
            let n = g.objects.plus_counters[self_obj.idx()];
            (n, n)
        } else {
            (0, 0)
        }
    }
}

/// Al Bhed Salvagers: your creatures and artifacts dying drain for one.
struct AlBhedSalvagers;

impl CardBehavior for AlBhedSalvagers {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::SomethingDied
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::SomethingDied {
            return;
        }
        let dead = ObjId(ctx.x as u16);
        let mine = g.objects.controller[dead.idx()] == ctx.controller;
        let kind_ok = dead == source || is_creature_or_artifact(g, dead);
        if mine && kind_ok {
            apply_effect(g, ctx, &Effect::LoseLife { amount: 1, to: Scope::Opponent });
            mtg_core::rules::gain_life(g, ctx.controller, 1);
        }
    }
}

/// Sephiroth, Planet's Heir: ETB shrink, and opposing deaths feed him.
struct SephirothPlanetsHeir;

impl CardBehavior for SephirothPlanetsHeir {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::SomethingDied)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                apply_effect(
                    g,
                    ctx,
                    &Effect::PumpUntilEndOfTurn {
                        power: -2,
                        toughness: -2,
                        what: Scope::CreaturesOpponentControls,
                    },
                );
                mtg_core::rules::state_based_actions(g);
            }
            TriggerKind::SomethingDied => {
                let dead = ObjId(ctx.x as u16);
                let theirs = g.objects.controller[dead.idx()] != ctx.controller;
                let was_creature = g.card(dead).types.has(TypeSet::CREATURE);
                if theirs && was_creature && g.on_battlefield(source) {
                    mtg_core::rules::put_plus_counters(g, source, 1);
                }
            }
            _ => {}
        }
    }
}

/// Ultimecia: ETB Sleep-half, and your combat damage draws.
struct Ultimecia;

impl CardBehavior for Ultimecia {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::CombatDamageToPlayer)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                apply_effect(g, ctx, &Effect::Tap { what: Scope::CreaturesOpponentControls });
            }
            TriggerKind::CombatDamageToPlayer => {
                apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
            }
            _ => {}
        }
    }
}

/// Thief's Knife: Job select gear whose bearer draws on connecting.
struct ThiefsKnife;

impl ThiefsKnife {
    fn base(&self) -> Equipment {
        let mut e = Equipment::job("{4}", (1, 1), "Rogue");
        e.job_select = true;
        e
    }
}

impl CardBehavior for ThiefsKnife {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.base().abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.base().resolve_activated(g, index, source, ctx);
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::CombatDamageToPlayer)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                self.base().resolve_trigger(g, kind, source, ctx);
            }
            TriggerKind::CombatDamageToPlayer => {
                // Only when the dealer is the equipped creature.
                let dealer = ObjId(ctx.x as u16);
                if g.objects.attached_to[source.idx()] == dealer {
                    apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
                }
            }
            _ => {}
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.base().static_pt_bonus(g, self_obj, other)
    }
    fn granted_subtypes(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Vec<mtg_core::card::SubtypeId> {
        self.base().granted_subtypes(g, self_obj, other)
    }
}

fn discard(g: &mut Game, o: ObjId) {
    let owner = g.objects.owner[o.idx()];
    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Graveyard, owner));
}

fn hand_picks(g: &Game, p: PlayerId) -> Vec<Pick> {
    g.hand(p).iter().map(|&o| Pick::Object(o)).collect()
}

fn creature_picks(g: &Game, p: PlayerId) -> Vec<Pick> {
    g.permanents_of(p)
        .filter(|&o| g.card(o).types.has(TypeSet::CREATURE))
        .map(Pick::Object)
        .collect()
}

/// Hecteyes: the opponent chooses their own discard.
struct Hecteyes;

impl CardBehavior for Hecteyes {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let opp = ctx.controller.opponent();
        if kind == TriggerKind::EntersBattlefield && !g.hand(opp).is_empty() {
            Resolution::NeedsChoice { player: opp, stage: 0 }
        } else {
            Resolution::Done
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source).opponent())
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        Resolution::Done
    }
}

/// Cornered by Black Mages: an opponent's sacrifice, their pick, then the
/// Wizard token either way.
struct CorneredByBlackMages;

impl CorneredByBlackMages {
    fn token(g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Wizard", count: 1, who: Scope::You });
    }
}

impl CardBehavior for CorneredByBlackMages {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Player).opponent()]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(victim) = ctx.target(0).player() else {
            Self::token(g, ctx);
            return Resolution::Done;
        };
        if creature_picks(g, victim).is_empty() {
            Self::token(g, ctx);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: victim, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        // The chooser is the targeted opponent of the spell's controller.
        creature_picks(g, g.controller(source).opponent())
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            mtg_core::rules::sacrifice_permanent(g, o);
        }
        Self::token(g, ctx);
        Resolution::Done
    }
}

/// Qiqirn Merchant: loot, and a Town-discounted cash-out.
struct QiqirnMerchant;

impl CardBehavior for QiqirnMerchant {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        // "{7}, ... costs {1} less for each Town you control" — the cost is
        // computed against the live board, so the discount is exact.
        let towns = count_of(g, g.controller(source), |g, o| has_subtype(g, o, "Town"));
        let discounted = format!("{{{}}}", 7usize.saturating_sub(towns));
        vec![
            AbilitySpec::new("{1}").tap(),
            AbilitySpec::new(&discounted)
                .tap()
                .sac_self()
                .effect(Effect::DrawCards { count: 3, who: Scope::You }),
        ]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if index != 0 {
            self.resolve_activated(g, index, source, ctx);
            return Resolution::Done;
        }
        apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
        if g.hand(ctx.controller).is_empty() {
            Resolution::Done
        } else {
            Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        Resolution::Done
    }
}

/// Summon: Anima. Chapters I-III are pure; IV suspends for the opponent's
/// sacrifice pick.
struct SummonAnima;

impl CardBehavior for SummonAnima {
    fn saga_chapters(&self) -> u8 {
        4
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Chapter {
            return Resolution::Done;
        }
        match ctx.x {
            1..=3 => {
                apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
                apply_effect(g, ctx, &Effect::LoseLife { amount: 1, to: Scope::You });
                Resolution::Done
            }
            4 => {
                let opp = ctx.controller.opponent();
                apply_effect(g, ctx, &Effect::LoseLife { amount: 3, to: Scope::Opponent });
                if creature_picks(g, opp).is_empty() {
                    Resolution::Done
                } else {
                    Resolution::NeedsChoice { player: opp, stage: 0 }
                }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        creature_picks(g, g.controller(source).opponent())
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            mtg_core::rules::sacrifice_permanent(g, o);
        }
        Resolution::Done
    }
}

/// Summon: G.F. Ifrit. "You may discard" is a real decline option.
struct SummonIfrit;

impl CardBehavior for SummonIfrit {
    fn saga_chapters(&self) -> u8 {
        4
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Chapter {
            return Resolution::Done;
        }
        match ctx.x {
            1 | 2 if !g.hand(ctx.controller).is_empty() => {
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            3 | 4 => {
                let mut pool = g.players[ctx.controller.idx()].pool;
                pool.add(Color::Red, 1);
                g.set_pool(ctx.controller, pool);
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let mut picks = hand_picks(g, g.controller(source));
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
            apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
        }
        Resolution::Done
    }
}

/// Surveil 1 as a suspended choice: the top card is real, visible state, so
/// the pick is just where it goes (CR 701.42). Index 0 = keep on top,
/// index 1 = graveyard.
fn surveil1_options(g: &Game, controller: PlayerId) -> Vec<Pick> {
    if g.library(controller).is_empty() {
        Vec::new()
    } else {
        vec![Pick::Index(0), Pick::Index(1)]
    }
}

fn surveil1_apply(g: &mut Game, controller: PlayerId, pick: Pick) {
    if pick == Pick::Index(1) {
        mtg_core::rules::mill_card(g, controller);
    }
    // One surveil event completed — "whenever you scry or surveil" (Matoya).
    mtg_core::rules::on_scry_or_surveil(g, controller);
}

/// Il Mheg Pixie: attack-triggered surveil 1.
struct IlMhegPixie;

impl CardBehavior for IlMhegPixie {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind == TriggerKind::Attacks && !g.library(ctx.controller).is_empty() {
            Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
        } else {
            Resolution::Done
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        surveil1_options(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        surveil1_apply(g, ctx.controller, pick);
        Resolution::Done
    }
}

/// Lunatic Pandora: surveil engine plus a one-shot removal cash-in.
struct LunaticPandora;

impl CardBehavior for LunaticPandora {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![
            AbilitySpec::new("{2}").tap(),
            AbilitySpec::new("{6}")
                .tap()
                .sac_self()
                .target(TargetRequirement::new(TargetKind::NonlandPermanent))
                .effect(Effect::Destroy { what: Scope::Target(0) }),
        ]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if index == 0 {
            if g.library(ctx.controller).is_empty() {
                Resolution::Done
            } else {
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
        } else {
            self.resolve_activated(g, index, source, ctx);
            Resolution::Done
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        surveil1_options(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        surveil1_apply(g, ctx.controller, pick);
        Resolution::Done
    }
}

/// World Map: two tutors differing in cost and how wide they search. The
/// pick is which matching library card to take (or Decline — a search "may"
/// fail to find); the shuffle afterward is deterministic, keyed on state.
struct WorldMap;

impl WorldMap {
    fn matches(g: &Game, o: ObjId, basic_only: bool) -> bool {
        let card = g.card(o);
        card.types.has(TypeSet::LAND)
            && (!basic_only || card.supertypes.has(mtg_core::card::SuperTypes::BASIC))
    }
    fn picks(g: &Game, p: PlayerId, basic_only: bool) -> Vec<Pick> {
        let mut picks: Vec<Pick> = g
            .zone(mtg_core::ids::ZoneKind::Library, p)
            .iter()
            .copied()
            .filter(|&o| Self::matches(g, o, basic_only))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
}

impl CardBehavior for WorldMap {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![
            AbilitySpec::new("{1}").tap().sac_self(),
            AbilitySpec::new("{3}").tap().sac_self(),
        ]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        // Stage doubles as "which ability": 0 = basics only, 1 = any land.
        let _ = g;
        Resolution::NeedsChoice { player: ctx.controller, stage: index as u16 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        Self::picks(g, g.controller(source), stage == 0)
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            g.move_to_zone(
                o,
                mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Hand, ctx.controller),
            );
        }
        mtg_core::rules::shuffle_library(g, ctx.controller);
        Resolution::Done
    }
}

/// Sandworm: Ravnica-style land destruction with a consolation tutor whose
/// pick belongs to the land's controller, not Sandworm's.
struct Sandworm;

impl CardBehavior for Sandworm {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Land)]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EntersBattlefield {
            return Resolution::Done;
        }
        let Some(land) = ctx.target(0).object() else { return Resolution::Done };
        if !g.on_battlefield(land) {
            return Resolution::Done;
        }
        let victim = g.controller(land);
        mtg_core::rules::destroy_permanent(g, land);
        // Stage encodes the chooser: 0 = P0, 1 = P1. `choice_options` cannot
        // see the destroyed land's controller any other way.
        Resolution::NeedsChoice { player: victim, stage: victim.0 as u16 }
    }
    fn choice_options(&self, g: &Game, _source: ObjId, stage: u16) -> Vec<Pick> {
        let chooser = PlayerId(stage as u8);
        let mut picks: Vec<Pick> = g
            .zone(mtg_core::ids::ZoneKind::Library, chooser)
            .iter()
            .copied()
            .filter(|&o| {
                g.card(o).types.has(TypeSet::LAND)
                    && g.card(o).supertypes.has(mtg_core::card::SuperTypes::BASIC)
            })
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let chooser = PlayerId(stage as u8);
        if let Pick::Object(o) = pick {
            g.move_to_zone(
                o,
                mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, chooser),
            );
            g.set_controller(o, chooser);
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            let ts = g.next_timestamp();
            g.set_obj_timestamp(o, ts);
            mtg_core::rules::on_permanent_entered(g, o);
        }
        mtg_core::rules::shuffle_library(g, chooser);
        Resolution::Done
    }
}

/// The 2/2 Bird token: landfall pump.
struct BirdToken;

impl CardBehavior for BirdToken {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourLandEnters
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        if kind == TriggerKind::YourLandEnters && g.on_battlefield(source) {
            g.pump_until_eot(source, 1, 0);
        }
    }
}

/// Shared saga skeleton: chapter dispatch with the chapter number in ctx.x.
macro_rules! saga {
    ($name:ident, $chapters:expr, |$g:ident, $source:ident, $ctx:ident, $ch:ident| $body:block) => {
        struct $name;
        impl CardBehavior for $name {
            fn saga_chapters(&self) -> u8 {
                $chapters
            }
            fn triggers_on(&self, kind: TriggerKind) -> bool {
                kind == TriggerKind::Chapter
            }
            fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
                if kind == TriggerKind::Chapter {
                    // The chapter about to be queued is lore as it stands.
                    Self::chapter_targets(g, source, g.objects.x_value[source.idx()])
                } else {
                    Vec::new()
                }
            }
            fn resolve_trigger(&self, $g: &mut Game, kind: TriggerKind, $source: ObjId, $ctx: &ResolveCtx) {
                if kind != TriggerKind::Chapter {
                    return;
                }
                let $ch = $ctx.x as u16;
                $body
            }
        }
    };
}

/// Summon: Primal Odin. Bespoke rather than via the saga macro: chapter II
/// grants an ability that has to keep watching combat afterward.
struct SummonOdin;

impl CardBehavior for SummonOdin {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::Chapter | TriggerKind::CombatDamageToPlayer)
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Chapter && g.objects.x_value[source.idx()] == 1 {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::Chapter => match ctx.x {
                1 => {
                    if let Some(t) = ctx.target(0).object() {
                        if g.on_battlefield(t) {
                            mtg_core::rules::destroy_permanent(g, t);
                        }
                    }
                }
                // II is the Zantetsuken grant, handled below as a watcher.
                3 => {
                    apply_effect(g, ctx, &Effect::DrawCards { count: 2, who: Scope::You });
                    apply_effect(g, ctx, &Effect::LoseLife { amount: 2, to: Scope::EachPlayer });
                }
                _ => {}
            },
            TriggerKind::CombatDamageToPlayer => {
                // "Whenever this creature deals combat damage to a player,
                // that player loses the game" — live once chapter II resolved
                // (lore >= 2) and only for Odin's own damage.
                let dealer = ObjId(ctx.x as u16);
                if dealer == source
                    && g.on_battlefield(source)
                    && g.objects.x_value[source.idx()] >= 2
                {
                    let loser = ctx.controller.opponent();
                    g.set_lost(loser, true);
                }
            }
            _ => {}
        }
    }
}

saga!(SummonRamuh, 3, |g, source, ctx, ch| {
    match ch {
        1 => {
            let n = g
                .zone(mtg_core::ids::ZoneKind::Graveyard, ctx.controller)
                .iter()
                .filter(|o| {
                    let ty = g.card(**o).types;
                    !ty.has(TypeSet::CREATURE) && !ty.has(TypeSet::LAND)
                })
                .count() as i32;
            apply_effect(g, ctx, &Effect::DealDamage { amount: n, to: Scope::Target(0) });
            let _ = source;
        }
        2 | 3 => {
            let wizards: Vec<ObjId> = g
                .permanents_of(ctx.controller)
                .filter(|&o| g.card(o).types.has(TypeSet::CREATURE) && has_subtype(g, o, "Wizard"))
                .collect();
            for w in wizards {
                g.pump_until_eot(w, 1, 0);
            }
        }
        _ => {}
    }
});

impl SummonRamuh {
    fn chapter_targets(_g: &Game, _source: ObjId, lore: u16) -> Vec<TargetRequirement> {
        if lore == 1 {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
}

saga!(SummonTitan, 3, |g, source, ctx, ch| {
    match ch {
        1 => apply_effect(g, ctx, &Effect::Mill { count: 5, who: Scope::You }),
        2 => {
            let lands: Vec<ObjId> = g
                .zone(mtg_core::ids::ZoneKind::Graveyard, ctx.controller)
                .iter()
                .copied()
                .filter(|&o| g.card(o).types.has(TypeSet::LAND))
                .collect();
            for land in lands {
                let owner = g.objects.owner[land.idx()];
                g.move_to_zone(
                    land,
                    mtg_core::ids::ZoneKey::new(mtg_core::ids::ZoneKind::Battlefield, owner),
                );
                g.set_controller(land, ctx.controller);
                g.add_flag(land, mtg_core::state::ObjFlags::TAPPED);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(land, ts);
                mtg_core::rules::on_permanent_entered(g, land);
            }
        }
        3 => {
            if let Some(t) = ctx.target(0).object() {
                if g.on_battlefield(t) {
                    let x = count_of(g, ctx.controller, |g, o| g.card(o).types.has(TypeSet::LAND))
                        as i16;
                    g.pump_until_eot(t, x, x);
                    g.grant_keywords_until_eot(t, Keywords::TRAMPLE);
                }
            }
            let _ = source;
        }
        _ => {}
    }
});

impl SummonTitan {
    fn chapter_targets(_g: &Game, source: ObjId, lore: u16) -> Vec<TargetRequirement> {
        if lore == 3 {
            // "another target creature you control"
            let _ = source;
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
}

saga!(SummonChocoMog, 4, |g, source, ctx, ch| {
    if (1..=4).contains(&ch) {
        let others: Vec<ObjId> = g
            .permanents_of(ctx.controller)
            .filter(|&o| o != source && g.card(o).types.has(TypeSet::CREATURE))
            .collect();
        for o in others {
            g.pump_until_eot(o, 1, 0);
        }
    }
});

impl SummonChocoMog {
    fn chapter_targets(_g: &Game, _source: ObjId, _lore: u16) -> Vec<TargetRequirement> {
        Vec::new()
    }
}

saga!(SummonGaruda, 3, |g, source, ctx, ch| {
    match ch {
        1 => {
            if let Some(t) = ctx.target(0).object() {
                if g.on_battlefield(t) {
                    g.add_damage(t, 4);
                    mtg_core::rules::state_based_actions(g);
                }
            }
            let _ = source;
        }
        2 | 3 => {
            if let Some(t) = ctx.target(0).object() {
                if g.on_battlefield(t) {
                    g.pump_until_eot(t, 1, 0);
                    g.grant_keywords_until_eot(t, Keywords::FLYING);
                }
            }
        }
        _ => {}
    }
});

impl SummonGaruda {
    fn chapter_targets(g: &Game, source: ObjId, lore: u16) -> Vec<TargetRequirement> {
        match lore {
            1 => vec![TargetRequirement::new(TargetKind::Creature).opponent()],
            2 | 3 => {
                let _ = (g, source);
                vec![TargetRequirement::new(TargetKind::Creature).yours()]
            }
            _ => Vec::new(),
        }
    }
}

saga!(SummonFatChocobo, 4, |g, source, ctx, ch| {
    match ch {
        1 => {
            apply_effect(g, ctx, &Effect::CreateToken { card_name: "Bird", count: 1, who: Scope::You });
            let _ = source;
        }
        2..=4 => {
            apply_effect(
                g,
                ctx,
                &Effect::GrantKeywordsUntilEndOfTurn {
                    keywords: Keywords::TRAMPLE,
                    what: Scope::CreaturesYouControl,
                },
            );
        }
        _ => {}
    }
});

impl SummonFatChocobo {
    fn chapter_targets(_g: &Game, _source: ObjId, _lore: u16) -> Vec<TargetRequirement> {
        Vec::new()
    }
}

saga!(SummonBahamut, 4, |g, source, ctx, ch| {
    match ch {
        1 | 2 => {
            if let Some(t) = ctx.target(0).object() {
                if g.on_battlefield(t) {
                    mtg_core::rules::destroy_permanent(g, t);
                }
            }
        }
        3 => apply_effect(g, ctx, &Effect::DrawCards { count: 2, who: Scope::You }),
        4 => {
            let total: u32 = g
                .permanents_of(ctx.controller)
                .filter(|&o| o != source)
                .map(|o| g.card(o).mana_cost.mana_value() as u32)
                .sum();
            apply_effect(
                g,
                ctx,
                &Effect::DealDamage { amount: total as i32, to: Scope::Opponent },
            );
        }
        _ => {}
    }
});

impl SummonBahamut {
    fn chapter_targets(_g: &Game, _source: ObjId, lore: u16) -> Vec<TargetRequirement> {
        if lore <= 2 {
            vec![TargetRequirement::new(TargetKind::NonlandPermanent).optional()]
        } else {
            Vec::new()
        }
    }
}

saga!(SummonShiva, 3, |g, source, ctx, ch| {
    match ch {
        // Heavenly Strike: tap and stun the targeted opposing creature.
        1 | 2 => {
            if let Some(o) = ctx.target(0).object() {
                if g.on_battlefield(o) {
                    g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                    g.add_stun_counters(o, 1);
                }
            }
            let _ = source;
        }
        // Diamond Dust: draw for each tapped creature your opponents control.
        3 => {
            let n = g
                .creatures_of(ctx.controller.opponent())
                .filter(|&o| g.has_flag(o, mtg_core::state::ObjFlags::TAPPED))
                .count();
            for _ in 0..n {
                mtg_core::rules::draw_card(g, ctx.controller);
            }
        }
        _ => {}
    }
});

impl SummonShiva {
    fn chapter_targets(_g: &Game, _source: ObjId, lore: u16) -> Vec<TargetRequirement> {
        if lore <= 2 {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
}

saga!(SummonKnightsOfRound, 5, |g, source, ctx, ch| {
    match ch {
        1..=4 => {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Knight", count: 3, who: Scope::You },
            );
            let _ = source;
        }
        // Ultimate End: the buff is until end of turn, the indestructible
        // counters are permanent (CR 122.1f). "Other": the saga itself — a
        // creature too — is excluded.
        5 => {
            let others: Vec<ObjId> = g
                .creatures_of(ctx.controller)
                .filter(|&o| o != source)
                .collect();
            for o in others {
                g.pump_until_eot(o, 2, 2);
                g.add_counter_keywords(o, Keywords::INDESTRUCTIBLE);
            }
        }
        _ => {}
    }
});

impl SummonKnightsOfRound {
    fn chapter_targets(_g: &Game, _source: ObjId, _lore: u16) -> Vec<TargetRequirement> {
        Vec::new()
    }
}


/// Lion Heart: ETB Shock plus a plain +2/+1 stick.
struct LionHeart;

impl CardBehavior for LionHeart {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        Equipment::plain("{2}", (2, 1)).abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        Equipment::plain("{2}", (2, 1)).resolve_activated(g, index, source, ctx);
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::AnyTarget)]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            apply_effect(g, ctx, &Effect::DealDamage { amount: 2, to: Scope::Target(0) });
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        Equipment::plain("{2}", (2, 1)).static_pt_bonus(g, self_obj, other)
    }
}

/// Coral Sword: flash (data), ETB attach to your creature + first strike EOT.
struct CoralSword;

impl CardBehavior for CoralSword {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        Equipment::plain("{1}", (1, 0)).abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        Equipment::plain("{1}", (1, 0)).resolve_activated(g, index, source, ctx);
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) && g.on_battlefield(source) {
                g.set_attached_to(source, t);
                g.grant_keywords_until_eot(t, Keywords::FIRST_STRIKE);
            }
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        Equipment::plain("{1}", (1, 0)).static_pt_bonus(g, self_obj, other)
    }
}

/// Circle of Power: draw 2, lose 2, Wizard token, then Wizards get +1/+0 and
/// lifelink until end of turn.
struct CircleOfPower;

impl CardBehavior for CircleOfPower {
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(g, ctx, &Effect::DrawCards { count: 2, who: Scope::You });
        apply_effect(g, ctx, &Effect::LoseLife { amount: 2, to: Scope::You });
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Wizard", count: 1, who: Scope::You });
        let wizards: Vec<ObjId> = g
            .permanents_of(ctx.controller)
            .filter(|o| has_subtype(g, *o, "Wizard"))
            .collect();
        for o in wizards {
            g.pump_until_eot(o, 1, 0);
            g.grant_keywords_until_eot(o, Keywords::LIFELINK);
        }
    }
}

/// Tellah, Great Sage: escalating rewards by mana spent on the cast.
struct Tellah;

impl CardBehavior for Tellah {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::CastNoncreature {
            return;
        }
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Hero", count: 1, who: Scope::You });
        if ctx.x >= 4 {
            apply_effect(g, ctx, &Effect::DrawCards { count: 2, who: Scope::You });
        }
        if ctx.x >= 8 && g.on_battlefield(source) {
            // Sacrifice bypasses indestructible (it is not destruction).
            mtg_core::rules::sacrifice_permanent(g, source);
            apply_effect(
                g,
                ctx,
                &Effect::DealDamage { amount: ctx.x as i32, to: Scope::Opponent },
            );
        }
    }
}

/// Shantotto: +X/+0 until end of turn per cast, X = mana spent; X >= 4 draws.
struct Shantotto;

impl CardBehavior for Shantotto {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::CastNoncreature {
            return;
        }
        if g.on_battlefield(source) {
            g.pump_until_eot(source, ctx.x as i16, 0);
        }
        if ctx.x >= 4 {
            apply_effect(g, ctx, &Effect::DrawCards { count: 1, who: Scope::You });
        }
    }
}

// --------------------------------------------- look-at-top and random order

/// The top `n` cards of `p`'s library, top first.
fn top_n(g: &Game, p: PlayerId, n: usize) -> Vec<ObjId> {
    g.library(p).iter().rev().take(n).copied().collect()
}

/// Food's "{2}, {T}, Sacrifice this token: You gain 3 life."
struct FoodToken;

impl CardBehavior for FoodToken {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}").tap().sac_self()]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, _source: ObjId, ctx: &ResolveCtx) {
        mtg_core::rules::gain_life(g, ctx.controller, 3);
    }
}

/// Ashe, Princess of Dalmasca: attacking digs five deep for an artifact;
/// the rest go under in a random order.
struct AshePrincessOfDalmasca;

impl CardBehavior for AshePrincessOfDalmasca {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Attacks {
            return Resolution::Done;
        }
        let w = g.library(ctx.controller).len().min(5);
        if w == 0 {
            return Resolution::Done;
        }
        if !top_n(g, ctx.controller, w).iter().any(|&o| g.card(o).types.has(TypeSet::ARTIFACT)) {
            mtg_core::rules::bottom_in_random_order(g, ctx.controller, w);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let w = g.library(p).len().min(5);
        let mut picks: Vec<Pick> = top_n(g, p, w)
            .into_iter()
            .filter(|&o| g.card(o).types.has(TypeSet::ARTIFACT))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        let mut w = g.library(p).len().min(5);
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
            w -= 1;
        }
        mtg_core::rules::bottom_in_random_order(g, p, w);
        Resolution::Done
    }
}

/// Ignis Scientia: ETB digs six for a land (tapped); his kitchen exiles a
/// graveyard card and cooks a Food if it fed on a creature.
struct IgnisScientia;

impl CardBehavior for IgnisScientia {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::EntersBattlefield {
            return Resolution::Done;
        }
        let w = g.library(ctx.controller).len().min(6);
        if w == 0 {
            return Resolution::Done;
        }
        if !top_n(g, ctx.controller, w).iter().any(|&o| g.card(o).types.has(TypeSet::LAND)) {
            mtg_core::rules::bottom_in_random_order(g, ctx.controller, w);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let w = g.library(p).len().min(6);
        let mut picks: Vec<Pick> = top_n(g, p, w)
            .into_iter()
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        let mut w = g.library(p).len().min(6);
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p));
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            w -= 1;
            mtg_core::rules::bottom_in_random_order(g, p, w);
            mtg_core::rules::on_permanent_entered(g, o);
            return Resolution::Done;
        }
        mtg_core::rules::bottom_in_random_order(g, p, w);
        Resolution::Done
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        let mut spec = AbilitySpec::new("{1}{G}{U}").tap();
        spec.targets = vec![TargetRequirement::new(TargetKind::CardInGraveyard)];
        vec![spec]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, _source: ObjId, ctx: &ResolveCtx) {
        let Some(o) = ctx.target(0).object() else { return };
        if g.zone_of(o) != ZoneKind::Graveyard {
            return;
        }
        let was_creature = g.card(o).types.has(TypeSet::CREATURE);
        let owner = g.objects.owner[o.idx()];
        g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        if was_creature {
            apply_effect(g, ctx, &Effect::CreateToken { card_name: "Food", count: 1, who: Scope::You });
        }
    }
}

/// Gilgamesh, Master-at-Arms: entering or attacking digs six deep and dumps
/// any number of Equipment onto the battlefield, then may strap one onto a
/// Samurai. Stage encoding: 1..=6 is "still picking, window is this big";
/// ATTACH_EQ and ATTACH_TO are the reflexive attach.
struct GilgameshMasterAtArms;

impl GilgameshMasterAtArms {
    const ATTACH_EQ: u16 = 101;
    const ATTACH_TO: u16 = 102;

    fn placed(g: &Game, p: PlayerId) -> Vec<ObjId> {
        g.permanents_of(p)
            .filter(|&o| g.objects.turn_marks[o.idx()] & MARK_PLACED != 0)
            .collect()
    }
    fn clear_placed(g: &mut Game, p: PlayerId) {
        let placed = Self::placed(g, p);
        for o in placed {
            let m = g.objects.turn_marks[o.idx()];
            g.set_turn_marks(o, m & !MARK_PLACED);
        }
    }
    fn samurai_of(g: &Game, p: PlayerId) -> Vec<ObjId> {
        g.permanents_of(p)
            .filter(|&o| g.is_creature(o) && has_subtype(g, o, "Samurai"))
            .collect()
    }
    /// Bottom the leftover window, then either open the attach step or clean
    /// up and finish.
    fn finish_picks(g: &mut Game, p: PlayerId, window: usize) -> Resolution {
        mtg_core::rules::bottom_in_random_order(g, p, window);
        if !Self::placed(g, p).is_empty() && !Self::samurai_of(g, p).is_empty() {
            return Resolution::NeedsChoice { player: p, stage: Self::ATTACH_EQ };
        }
        Self::clear_placed(g, p);
        Resolution::Done
    }
}

impl CardBehavior for GilgameshMasterAtArms {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::Attacks)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let p = ctx.controller;
        let w = g.library(p).len().min(6);
        if w == 0 {
            return Resolution::Done;
        }
        if !top_n(g, p, w).iter().any(|&o| has_subtype(g, o, "Equipment")) {
            mtg_core::rules::bottom_in_random_order(g, p, w);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: p, stage: w as u16 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        match stage {
            Self::ATTACH_EQ => {
                let mut picks: Vec<Pick> =
                    Self::placed(g, p).into_iter().map(Pick::Object).collect();
                picks.push(Pick::Decline);
                picks
            }
            Self::ATTACH_TO => {
                let mut picks: Vec<Pick> =
                    Self::samurai_of(g, p).into_iter().map(Pick::Object).collect();
                picks.push(Pick::Decline);
                picks
            }
            w => {
                let mut picks: Vec<Pick> = top_n(g, p, w as usize)
                    .into_iter()
                    .filter(|&o| has_subtype(g, o, "Equipment"))
                    .map(Pick::Object)
                    .collect();
                picks.push(Pick::Decline);
                picks
            }
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        match stage {
            Self::ATTACH_EQ => match pick {
                Pick::Object(e) => {
                    g.set_stack_targets(ctx.source, &[Target::Object(e)]);
                    Resolution::NeedsChoice { player: p, stage: Self::ATTACH_TO }
                }
                _ => {
                    Self::clear_placed(g, p);
                    Resolution::Done
                }
            },
            Self::ATTACH_TO => {
                if let Pick::Object(s) = pick {
                    if let Some(e) = g.stack_targets(ctx.source).first().and_then(|t| t.object())
                    {
                        if g.on_battlefield(e) && g.on_battlefield(s) {
                            g.set_attached_to(e, s);
                        }
                    }
                }
                Self::clear_placed(g, p);
                Resolution::Done
            }
            w => {
                let w = w as usize;
                match pick {
                    Pick::Object(e) => {
                        g.move_to_zone(
                            e,
                            mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p),
                        );
                        g.add_flag(e, mtg_core::state::ObjFlags::SUMMONING_SICK);
                        let m = g.objects.turn_marks[e.idx()];
                        g.set_turn_marks(e, m | MARK_PLACED);
                        mtg_core::rules::on_permanent_entered(g, e);
                        let left = w - 1;
                        let more = left > 0
                            && top_n(g, p, left).iter().any(|&o| has_subtype(g, o, "Equipment"));
                        if more {
                            Resolution::NeedsChoice { player: p, stage: left as u16 }
                        } else {
                            GilgameshMasterAtArms::finish_picks(g, p, left)
                        }
                    }
                    _ => GilgameshMasterAtArms::finish_picks(g, p, w),
                }
            }
        }
    }
}

/// The turn-mark bit Gilgamesh uses to remember what he just put onto the
/// battlefield across his attach stages. Cleared when the resolution ends,
/// and by the turn boundary like every turn mark.
const MARK_PLACED: u8 = 1 << 4;

/// The Regalia: attacking reveals down to a land and ramps it in tapped.
struct TheRegalia;

impl CardBehavior for TheRegalia {
    fn crew_cost(&self) -> u8 {
        1
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Attacks {
            return;
        }
        let p = ctx.controller;
        let lib = g.library(p);
        // Reveal from the top until a land: position of the first land,
        // counting from the top.
        let land_at = lib.iter().rev().position(|&o| g.card(o).types.has(TypeSet::LAND));
        match land_at {
            Some(k) => {
                let land = top_n(g, p, k + 1)[k];
                g.move_to_zone(land, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p));
                g.add_flag(land, mtg_core::state::ObjFlags::TAPPED);
                g.add_flag(land, mtg_core::state::ObjFlags::SUMMONING_SICK);
                mtg_core::rules::bottom_in_random_order(g, p, k);
                mtg_core::rules::on_permanent_entered(g, land);
            }
            None => {
                // Everything was revealed and nothing hit: it all goes under.
                let n = g.library(p).len();
                mtg_core::rules::bottom_in_random_order(g, p, n);
            }
        }
    }
}

/// Commune with Beavers: dig three for something a beaver would respect;
/// the rest go under in an order you choose (stage 10 + k = "k left to
/// order").
struct CommuneWithBeavers;

impl CommuneWithBeavers {
    const ORDER_BASE: u16 = 10;

    fn qualifies(g: &Game, o: ObjId) -> bool {
        let ty = g.card(o).types;
        ty.has(TypeSet::ARTIFACT) || ty.has(TypeSet::CREATURE) || ty.has(TypeSet::LAND)
    }
    fn bottom_stage(g: &mut Game, p: PlayerId, left: usize) -> Resolution {
        match left {
            0 => Resolution::Done,
            1 => {
                let card = top_n(g, p, 1)[0];
                g.move_to_zone_bottom(card, mtg_core::ids::ZoneKey::new(ZoneKind::Library, p));
                Resolution::Done
            }
            k => Resolution::NeedsChoice {
                player: p,
                stage: Self::ORDER_BASE + k as u16,
            },
        }
    }
}

impl CardBehavior for CommuneWithBeavers {
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let p = ctx.controller;
        let w = g.library(p).len().min(3);
        if w == 0 {
            return Resolution::Done;
        }
        if !top_n(g, p, w).iter().any(|&o| Self::qualifies(g, o)) {
            return Self::bottom_stage(g, p, w);
        }
        Resolution::NeedsChoice { player: p, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        if stage >= Self::ORDER_BASE {
            let k = (stage - Self::ORDER_BASE) as usize;
            // "Put this one on the bottom next."
            return top_n(g, p, k).into_iter().map(Pick::Object).collect();
        }
        let w = g.library(p).len().min(3);
        let mut picks: Vec<Pick> = top_n(g, p, w)
            .into_iter()
            .filter(|&o| Self::qualifies(g, o))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        if stage >= Self::ORDER_BASE {
            let k = (stage - Self::ORDER_BASE) as usize;
            if let Pick::Object(o) = pick {
                g.move_to_zone_bottom(o, mtg_core::ids::ZoneKey::new(ZoneKind::Library, p));
            }
            return Self::bottom_stage(g, p, k.saturating_sub(1));
        }
        let mut w = g.library(p).len().min(3);
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
            w -= 1;
        }
        Self::bottom_stage(g, p, w)
    }
}

/// Memories Returning: reveal five, and the players alternate assigning
/// them — three to your hand, two to your bottom, opponent picking which.
/// Stage encoding: (window << 3) | step, steps 0/2 yours, 1/3 theirs.
struct MemoriesReturning;

impl MemoriesReturning {
    fn window(stage: u16) -> usize {
        (stage >> 3) as usize
    }
    fn step(stage: u16) -> u16 {
        stage & 7
    }
    fn stage(window: usize, step: u16) -> u16 {
        ((window as u16) << 3) | step
    }
    fn chooser(p: PlayerId, step: u16) -> PlayerId {
        if step % 2 == 0 {
            p
        } else {
            p.opponent()
        }
    }
}

impl CardBehavior for MemoriesReturning {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{7}{U}{U}")
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let p = ctx.controller;
        let w = g.library(p).len().min(5);
        if w == 0 {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: p, stage: Self::stage(w, 0) }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        top_n(g, p, Self::window(stage)).into_iter().map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        let w = Self::window(stage);
        let step = Self::step(stage);
        if let Pick::Object(o) = pick {
            if step % 2 == 0 {
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
            } else {
                g.move_to_zone_bottom(o, mtg_core::ids::ZoneKey::new(ZoneKind::Library, p));
            }
        }
        let left = w - 1;
        if step >= 3 || left == 0 {
            // "Put the other into your hand" — whatever remains of the
            // reveal is yours (do as much as possible with a short library).
            for o in top_n(g, p, left) {
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
            }
            return Resolution::Done;
        }
        let next = step + 1;
        Resolution::NeedsChoice {
            player: Self::chooser(p, next),
            stage: Self::stage(left, next),
        }
    }
}

// ----------------------------------------------------- straggler sweep no. 1

/// Tidus, Blitzball Star: artifacts feed his counters; attacking taps a
/// defender.
struct TidusBlitzballStar;

impl CardBehavior for TidusBlitzballStar {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YourArtifactEnters | TriggerKind::Attacks)
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Attacks {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::YourArtifactEnters => {
                if g.on_battlefield(source) {
                    mtg_core::rules::put_plus_counters(g, source, 1);
                }
            }
            TriggerKind::Attacks => {
                apply_effect(g, ctx, &Effect::Tap { what: Scope::Target(0) });
            }
            _ => {}
        }
    }
}

/// Locke Cole: connecting loots.
struct LockeCole;

impl CardBehavior for LockeCole {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        x == Some(source.0) // Locke himself dealt the damage.
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        mtg_core::rules::draw_card(g, ctx.controller);
        if g.hand(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            discard(g, o);
        }
        Resolution::Done
    }
}

/// Seymour Flux: an upkeep tithe of 1 life for a card and a counter.
struct SeymourFlux;

impl CardBehavior for SeymourFlux {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Upkeep
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if g.players[ctx.controller.idx()].life < 1 {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Index(0), Pick::Decline]
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if matches!(pick, Pick::Index(0)) {
            mtg_core::rules::lose_life(g, ctx.controller, 1);
            mtg_core::rules::draw_card(g, ctx.controller);
            let src = g.objects.ability_source[ctx.source.idx()];
            if g.on_battlefield(src) {
                mtg_core::rules::put_plus_counters(g, src, 1);
            }
            mtg_core::rules::state_based_actions(g);
        }
        Resolution::Done
    }
}

/// Starting Town: unhurried early, tapped late; pays life for color.
struct StartingTown;

impl CardBehavior for StartingTown {
    fn enters_adjust(&self, g: &mut Game, obj: ObjId) {
        let c = g.controller(obj);
        // Whose turn is it, and which of their turns is it? P0 acts on the
        // odd global turns, P1 on the even ones.
        let own_turn_running = if g.turn % 2 == 1 {
            (g.active == PlayerId::P0).then_some((g.turn + 1) / 2)
        } else {
            (g.active == PlayerId::P1).then_some(g.turn / 2)
        };
        let untapped = g.active == c && own_turn_running.is_some_and(|n| n <= 3);
        if !untapped {
            g.add_flag(obj, mtg_core::state::ObjFlags::TAPPED);
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        // "{T}, Pay 1 life: Add one mana of any color" — five costed mana
        // abilities (CR 605.1a). The plain {T}: Add {C} half is data.
        [Color::White, Color::Blue, Color::Black, Color::Red, Color::Green]
            .into_iter()
            .map(|c| {
                let mut s = AbilitySpec::new("").tap().pay_life(1);
                s.adds_mana = Some(c);
                s
            })
            .collect()
    }
}

/// Town Greeter: ETB mill four, shop for a land among them (stage = how
/// many actually went in, so the window survives replacement effects).
struct TownGreeter;

impl CardBehavior for TownGreeter {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let p = ctx.controller;
        let before = g.zone(ZoneKind::Graveyard, p).len();
        mtg_core::rules::mill_cards(g, p, 4);
        let milled = g.zone(ZoneKind::Graveyard, p).len() - before;
        let any_land = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .rev()
            .take(milled)
            .any(|&o| g.card(o).types.has(TypeSet::LAND));
        if milled == 0 || !any_land {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: p, stage: milled as u16 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .rev()
            .take(stage as usize)
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let town = has_subtype(g, o, "Town");
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, ctx.controller));
            if town {
                mtg_core::rules::gain_life(g, ctx.controller, 2);
            }
        }
        Resolution::Done
    }
}

/// Self-Destruct: one of your creatures blows its power at any other target
/// and at itself.
struct SelfDestruct;

impl CardBehavior for SelfDestruct {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        // CR 601.4d keeps the two slots distinct, which is exactly "any
        // *other* target".
        vec![
            TargetRequirement::new(TargetKind::Creature).yours(),
            TargetRequirement::new(TargetKind::AnyTarget),
        ]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(c) = ctx.target(0).object() else { return };
        if !g.on_battlefield(c) {
            return;
        }
        let x = mtg_core::rules::derived_pt(g, c).0.max(0) as i32;
        apply_effect(g, ctx, &Effect::DealDamage { amount: x, to: Scope::Target(1) });
        apply_effect(g, ctx, &Effect::DealDamage { amount: x, to: Scope::Target(0) });
    }
}

/// Rook Turret: other arriving artifacts let it loot.
struct RookTurret;

impl CardBehavior for RookTurret {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourArtifactEnters
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        x != Some(source.0) // "another artifact"
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if g.library(ctx.controller).is_empty() && g.hand(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        match stage {
            0 => vec![Pick::Index(0), Pick::Decline], // draw, or don't
            _ => hand_picks(g, g.controller(source)),
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        match (stage, pick) {
            (0, Pick::Index(0)) => {
                mtg_core::rules::draw_card(g, ctx.controller);
                if g.hand(ctx.controller).is_empty() {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 1 }
            }
            (1, Pick::Object(o)) => {
                discard(g, o);
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
}

/// Aerith Gainsborough: life gain feeds her; her death passes it on, at the
/// size she died with (the dies trigger carries last-known counters in x).
struct AerithGainsborough;

impl CardBehavior for AerithGainsborough {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YouGainLife | TriggerKind::Dies)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::YouGainLife => {
                if g.on_battlefield(source) {
                    mtg_core::rules::put_plus_counters(g, source, 1);
                }
            }
            TriggerKind::Dies => {
                let x = ctx.x as i16;
                if x == 0 {
                    return;
                }
                let legends: Vec<ObjId> = g
                    .permanents_of(ctx.controller)
                    .filter(|&o| {
                        g.is_creature(o)
                            && g.card(o).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY)
                    })
                    .collect();
                for o in legends {
                    mtg_core::rules::put_plus_counters(g, o, x);
                }
            }
            _ => {}
        }
    }
}

/// Rinoa Heartilly: Angelo arrives with her; attacking swells another of
/// your creatures by your headcount.
struct RinoaHeartilly;

impl CardBehavior for RinoaHeartilly {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::Attacks)
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Attacks {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        _g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::Attacks || t != Target::Object(source) // "another"
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                apply_effect(
                    g,
                    ctx,
                    &Effect::CreateToken { card_name: "Angelo", count: 1, who: Scope::You },
                );
            }
            TriggerKind::Attacks => {
                let n = g.creatures_of(ctx.controller).count() as i16;
                if let Some(o) = ctx.target(0).object() {
                    if g.on_battlefield(o) {
                        g.pump_until_eot(o, n, n);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Gladiolus Amicitia: ETB fetches a land to the battlefield tapped;
/// landfall pumps another of your creatures.
struct GladiolusAmicitia;

impl CardBehavior for GladiolusAmicitia {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::YourLandEnters)
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::YourLandEnters {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        _g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::YourLandEnters || t != Target::Object(source) // "another"
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::EntersBattlefield => {
                let any =
                    g.library(ctx.controller).iter().any(|&o| g.card(o).types.has(TypeSet::LAND));
                if !any {
                    mtg_core::rules::shuffle_library(g, ctx.controller);
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::YourLandEnters => {
                if let Some(o) = ctx.target(0).object() {
                    if g.on_battlefield(o) {
                        g.pump_until_eot(o, 2, 2);
                        g.grant_keywords_until_eot(o, Keywords::TRAMPLE);
                    }
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, ctx.controller));
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            mtg_core::rules::shuffle_library(g, ctx.controller);
            mtg_core::rules::on_permanent_entered(g, o);
        } else {
            mtg_core::rules::shuffle_library(g, ctx.controller);
        }
        Resolution::Done
    }
}

/// Stiltzkin, Moogle Merchant: gives a permanent away for a card. Two
/// players means "target opponent" has exactly one legal choice, so the
/// player target is implicit; the donation runs through the gain_control
/// funnel and so feeds "opponent gains control" watchers.
struct StiltzkinMoogleMerchant;

impl CardBehavior for StiltzkinMoogleMerchant {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        let mut s = AbilitySpec::new("{2}").tap();
        s.targets = vec![TargetRequirement::new(TargetKind::Permanent).yours()];
        s.target_filters = vec![Some(|_g: &Game, source: ObjId, t: ObjId| t != source)];
        vec![s]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, _source: ObjId, ctx: &ResolveCtx) {
        let Some(t) = ctx.target(0).object() else { return };
        if !g.on_battlefield(t) || g.controller(t) != ctx.controller {
            return;
        }
        let opp = ctx.controller.opponent();
        mtg_core::rules::gain_control(g, t, opp, false);
        if g.controller(t) == opp {
            mtg_core::rules::draw_card(g, ctx.controller);
        }
    }
}

/// Squall, SeeD Mercenary: lone attackers cut twice; connecting reanimates
/// something cheap.
struct SquallSeedMercenary;

impl CardBehavior for SquallSeedMercenary {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YouAttack | TriggerKind::CombatDamageToPlayer)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        match kind {
            // "Whenever a creature you control attacks alone."
            TriggerKind::YouAttack => {
                g.battlefield()
                    .iter()
                    .filter(|&&o| g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING))
                    .count()
                    == 1
            }
            TriggerKind::CombatDamageToPlayer => x == Some(source.0),
            _ => true,
        }
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::CombatDamageToPlayer {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::CombatDamageToPlayer {
            return true;
        }
        let Target::Object(o) = t else { return false };
        g.card(o).types.is_permanent() && g.card(o).mana_cost.mana_value() <= 3
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::YouAttack => {
                let attackers: Vec<ObjId> = g
                    .battlefield()
                    .iter()
                    .copied()
                    .filter(|&o| g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING))
                    .collect();
                // Re-checked on resolution (CR 603.4).
                if let [lone] = attackers.as_slice() {
                    g.grant_keywords_until_eot(*lone, Keywords::DOUBLE_STRIKE);
                }
            }
            TriggerKind::CombatDamageToPlayer => {
                if let Some(o) = ctx.target(0).object() {
                    if g.zone_of(o) == ZoneKind::Graveyard {
                        mtg_core::rules::leave_graveyard(
                            g,
                            o,
                            mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, ctx.controller),
                        );
                        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                        mtg_core::rules::on_permanent_entered(g, o);
                    }
                }
            }
            _ => {}
        }
    }
}

// ----------------------------------------------------- straggler sweep no. 2

/// A-Vivi Ornitier: the Alchemy rebalance — the mana burst taps instead of
/// being once-a-turn, and the cast trigger pings as real damage.
struct AVivi;

impl CardBehavior for AVivi {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        let x = mtg_core::rules::derived_pt(g, source).0.max(0) as u8;
        (0..=x)
            .map(|u| AbilitySpec::new("").tap().mana_multi(vec![(Color::Blue, u), (Color::Red, x - u)]))
            .collect()
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CastNoncreature && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
            apply_effect(g, ctx, &Effect::DealDamage { amount: 1, to: Scope::Opponent });
        }
    }
}

/// Blitzball: mana rock (data) with a victory-lap cash-out.
struct Blitzball;

fn opponent_took_legendary_damage(g: &Game, o: ObjId) -> bool {
    g.players[g.controller(o).opponent().idx()].legendary_damaged_this_turn
}

impl CardBehavior for Blitzball {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("").tap().sac_self().only_if(opponent_took_legendary_damage)]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, _source: ObjId, ctx: &ResolveCtx) {
        mtg_core::rules::draw_card(g, ctx.controller);
        mtg_core::rules::draw_card(g, ctx.controller);
    }
}

/// Ninja's Blades: the Job cycle's Ninja — the bearer's connects loot, and
/// the victim pays the discarded card's mana value in life.
struct NinjasBlades {
    inner: Equipment,
}

impl CardBehavior for NinjasBlades {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.inner.resolve_activated(g, index, source, ctx);
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.inner.static_pt_bonus(g, self_obj, other)
    }
    fn granted_subtypes(
        &self,
        g: &Game,
        self_obj: ObjId,
        other: ObjId,
    ) -> Vec<mtg_core::card::SubtypeId> {
        self.inner.granted_subtypes(g, self_obj, other)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        self.inner.triggers_on(kind) || kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        if kind != TriggerKind::CombatDamageToPlayer {
            return true;
        }
        // Granted to the bearer: only its own connects count.
        x == Some(g.objects.attached_to[source.idx()].0)
            && g.objects.attached_to[source.idx()].is_some()
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::CombatDamageToPlayer {
            self.inner.resolve_trigger(g, kind, source, ctx);
            return Resolution::Done;
        }
        mtg_core::rules::draw_card(g, ctx.controller);
        if g.hand(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        hand_picks(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            let mv = g.card(o).mana_cost.mana_value() as i32;
            discard(g, o);
            // Two players: the damaged player is the opponent.
            mtg_core::rules::lose_life(g, ctx.controller.opponent(), mv);
            mtg_core::rules::state_based_actions(g);
        }
        Resolution::Done
    }
}

/// Summoner's Grimoire: the Job cycle's Shaman — the bearer's attacks
/// unload a creature from hand, sagas arriving tapped and attacking.
struct SummonersGrimoire {
    inner: Equipment,
}

impl CardBehavior for SummonersGrimoire {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.inner.resolve_activated(g, index, source, ctx);
    }
    fn granted_subtypes(
        &self,
        g: &Game,
        self_obj: ObjId,
        other: ObjId,
    ) -> Vec<mtg_core::card::SubtypeId> {
        self.inner.granted_subtypes(g, self_obj, other)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        self.inner.triggers_on(kind) || kind == TriggerKind::Attacks
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Attacks {
            self.inner.resolve_trigger(g, kind, source, ctx);
            return Resolution::Done;
        }
        let any = g.hand(ctx.controller).iter().any(|&o| g.card(o).types.has(TypeSet::CREATURE));
        if !any {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .hand(p)
            .iter()
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::CREATURE))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, ctx.controller));
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            if g.card(o).types.has(TypeSet::ENCHANTMENT) {
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                g.add_flag(o, mtg_core::state::ObjFlags::ATTACKING);
            }
            mtg_core::rules::on_permanent_entered(g, o);
        }
        Resolution::Done
    }
}

/// Garnet, Princess of Alexandria: attacking trades her Sagas' lore for
/// counters, each Saga at most once (a turn-mark scratch bit remembers who
/// already paid this resolution).
struct GarnetPrincessOfAlexandria;

/// Per-resolution scratch bit, sibling of Gilgamesh's MARK_PLACED.
const MARK_TOUCHED: u8 = 1 << 5;

impl GarnetPrincessOfAlexandria {
    fn eligible(g: &Game, p: PlayerId) -> Vec<ObjId> {
        g.permanents_of(p)
            .filter(|&o| {
                has_subtype(g, o, "Saga")
                    && g.objects.x_value[o.idx()] >= 1
                    && g.objects.turn_marks[o.idx()] & MARK_TOUCHED == 0
            })
            .collect()
    }
    fn clear_marks(g: &mut Game, p: PlayerId) {
        let touched: Vec<ObjId> = g
            .permanents_of(p)
            .filter(|&o| g.objects.turn_marks[o.idx()] & MARK_TOUCHED != 0)
            .collect();
        for o in touched {
            let m = g.objects.turn_marks[o.idx()];
            g.set_turn_marks(o, m & !MARK_TOUCHED);
        }
    }
}

impl CardBehavior for GarnetPrincessOfAlexandria {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if Self::eligible(g, ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let mut picks: Vec<Pick> =
            Self::eligible(g, g.controller(source)).into_iter().map(Pick::Object).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        if let Pick::Object(saga) = pick {
            // Removing lore does not rewind chapters (the card says so).
            let lore = g.objects.x_value[saga.idx()];
            g.set_x_value(saga, lore.saturating_sub(1));
            let m = g.objects.turn_marks[saga.idx()];
            g.set_turn_marks(saga, m | MARK_TOUCHED);
            let garnet = g.objects.ability_source[ctx.source.idx()];
            if g.on_battlefield(garnet) {
                mtg_core::rules::put_plus_counters(g, garnet, 1);
            }
            if !Self::eligible(g, p).is_empty() {
                return Resolution::NeedsChoice { player: p, stage: 0 };
            }
        }
        Self::clear_marks(g, p);
        Resolution::Done
    }
}

/// Choco, Seeker of Paradise: bird raids dig as deep as the flock, keep one
/// card, ramp the lands, and pitch the rest. Stage encoding: below 100 the
/// hand pick's window; 100 + k the land-deploy phase with k cards left.
struct ChocoSeekerOfParadise;

impl ChocoSeekerOfParadise {
    const DEPLOY_BASE: u16 = 100;

    fn dump(g: &mut Game, p: PlayerId, k: usize) {
        for o in top_n(g, p, k) {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
        }
    }
    fn deploy_stage(g: &mut Game, p: PlayerId, k: usize) -> Resolution {
        let lands =
            top_n(g, p, k).iter().any(|&o| g.card(o).types.has(TypeSet::LAND));
        if k == 0 || !lands {
            Self::dump(g, p, k);
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: p, stage: Self::DEPLOY_BASE + k as u16 }
    }
}

impl CardBehavior for ChocoSeekerOfParadise {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YouAttack | TriggerKind::YourLandEnters)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        _source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::YouAttack
            || g.battlefield().iter().any(|&o| {
                g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING) && has_subtype(g, o, "Bird")
            })
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::YourLandEnters => {
                if g.on_battlefield(source) {
                    g.pump_until_eot(source, 1, 0);
                }
                Resolution::Done
            }
            TriggerKind::YouAttack => {
                let birds = g
                    .battlefield()
                    .iter()
                    .filter(|&&o| {
                        g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING)
                            && has_subtype(g, o, "Bird")
                    })
                    .count();
                let w = g.library(ctx.controller).len().min(birds);
                if w == 0 {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: w as u16 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        if stage >= Self::DEPLOY_BASE {
            let k = (stage - Self::DEPLOY_BASE) as usize;
            let mut picks: Vec<Pick> = top_n(g, p, k)
                .into_iter()
                .filter(|&o| g.card(o).types.has(TypeSet::LAND))
                .map(Pick::Object)
                .collect();
            picks.push(Pick::Decline);
            return picks;
        }
        // The hand pick is "you may put one of them into your hand".
        let mut picks: Vec<Pick> =
            top_n(g, p, stage as usize).into_iter().map(Pick::Object).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        if stage >= Self::DEPLOY_BASE {
            let k = (stage - Self::DEPLOY_BASE) as usize;
            if let Pick::Object(o) = pick {
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p));
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                mtg_core::rules::on_permanent_entered(g, o);
                return Self::deploy_stage(g, p, k - 1);
            }
            Self::dump(g, p, k);
            return Resolution::Done;
        }
        let mut w = stage as usize;
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
            w -= 1;
        }
        Self::deploy_stage(g, p, w)
    }
}

// ----------------------------------------------------------- copy effects

/// Sin, Spira's Punishment: entering or attacking dredges a random
/// permanent card out of your graveyard as a tapped token copy — and keeps
/// going while it hits lands.
struct SinSpirasPunishment;

impl CardBehavior for SinSpirasPunishment {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::Attacks)
    }
    fn resolve_trigger(&self, g: &mut Game, _kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        loop {
            let cands: Vec<ObjId> = g
                .zone(ZoneKind::Graveyard, ctx.controller)
                .iter()
                .copied()
                .filter(|&o| g.card(o).types.is_permanent())
                .collect();
            if cands.is_empty() {
                return;
            }
            // "At random" on the deterministic hash-keyed convention; each
            // exile-and-copy changes the state, so repeats draw fresh.
            let mut seed = g.hash | 1;
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let picked = cands[((seed >> 24) % cands.len() as u64) as usize];
            let card = g.objects.card[picked.idx()];
            let was_land = g.card(picked).types.has(TypeSet::LAND);
            let owner = g.objects.owner[picked.idx()];
            g.move_to_zone(picked, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
            let t = mtg_core::rules::token_copy(g, card, ctx.controller, true);
            mtg_core::rules::on_permanent_entered(g, t);
            if !was_land {
                return;
            }
        }
    }
}

/// Ardyn, the Usurper: a Demon lord whose Starscourge raises graveyard
/// creatures as 5/5 black Demon token copies.
struct ArdynTheUsurper;

impl CardBehavior for ArdynTheUsurper {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if g.is_creature(other)
            && g.controller(other) == g.controller(self_obj)
            && has_subtype(g, other, "Demon")
        {
            Keywords::MENACE.union(Keywords::LIFELINK).union(Keywords::HASTE)
        } else {
            Keywords::EMPTY
        }
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::BeginCombat
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::BeginCombat {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).optional()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::BeginCombat {
            return true;
        }
        let Target::Object(o) = t else { return false };
        g.card(o).types.has(TypeSet::CREATURE)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::BeginCombat {
            return;
        }
        let Some(o) = ctx.target(0).object() else { return };
        if g.zone_of(o) != ZoneKind::Graveyard {
            return;
        }
        let card = g.objects.card[o.idx()];
        let owner = g.objects.owner[o.idx()];
        g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        // "...except it's a 5/5 black Demon" (CR 707.2a): base P/T and the
        // creature type replaced on the token. (Color is not tracked
        // per-object — nothing in this pool observes a battlefield object's
        // color, so the black-ness has no observer to disagree with.)
        let t = mtg_core::rules::token_copy(g, card, ctx.controller, false);
        g.set_base_power(t, 5);
        g.set_base_toughness(t, 5);
        let demon = g.db.find_subtype("Demon");
        g.set_subtype_override(t, demon);
        g.add_flag(t, mtg_core::state::ObjFlags::SUBTYPE_REPLACES);
        mtg_core::rules::on_permanent_entered(g, t);
    }
}

// ------------------------------------------- floating cast watchers + copies

/// The target requirements of a spell on the stack, mode-aware.
fn spell_target_reqs(g: &Game, spell: ObjId) -> Vec<TargetRequirement> {
    let Some(b) = g.behaviors.get(g.card(spell).behavior) else {
        return Vec::new();
    };
    if b.modes(g, spell) > 0 {
        b.mode_targets(g, spell, g.objects.ability_kind[spell.idx()])
    } else {
        b.targets(g, spell)
    }
}

/// Retarget options for one slot of a spell copy: every legal target,
/// objects as `Pick::Object`, players as `Pick::Index(player)`, plus
/// `Decline` for "keep the copied target" ("you may choose new targets").
fn retarget_options(g: &Game, spell: ObjId, slot: usize, chooser: PlayerId) -> Vec<Pick> {
    let reqs = spell_target_reqs(g, spell);
    let Some(req) = reqs.get(slot) else { return vec![Pick::Decline] };
    let b = g.behaviors.get(g.card(spell).behavior);
    let mut picks: Vec<Pick> = mtg_core::movegen::legal_targets_for(g, req, chooser)
        .into_iter()
        .filter(|t| b.is_none_or(|b| b.target_legal(g, spell, slot, *t)))
        .map(|t| match t {
            Target::Object(o) => Pick::Object(o),
            Target::Player(p) => Pick::Index(p.0),
            _ => Pick::Decline,
        })
        .collect();
    picks.push(Pick::Decline);
    picks
}

/// Shared staged resolution for "copy that spell; you may choose new targets
/// for the copy (or copies)". Stage encoding: `1000 * copy_number + slot`,
/// disjoint from any saga chapter stage. The watcher's own target list
/// carries `[spell, copy1, copy2]` across stages.
fn copy_watch_resolve(g: &mut Game, ctx: &ResolveCtx) -> Resolution {
    let Some(spell) = ctx.target(0).object() else {
        return Resolution::Done;
    };
    if g.zone_of(spell) != ZoneKind::Stack {
        return Resolution::Done; // countered before the watcher resolved
    }
    copy_watch_make(g, ctx, 1)
}

fn copy_watch_make(g: &mut Game, ctx: &ResolveCtx, copy_no: usize) -> Resolution {
    let spell = ctx.target(0).object().expect("checked by copy_watch_resolve");
    let c = mtg_core::rules::copy_spell(g, spell, ctx.controller);
    let mut t = g.stack_targets(ctx.source);
    while t.len() <= copy_no {
        t.push(Target::None);
    }
    t[copy_no] = Target::Object(c);
    g.set_stack_targets(ctx.source, &t);
    copy_watch_slot(g, ctx, copy_no, 0)
}

fn copy_watch_slot(g: &mut Game, ctx: &ResolveCtx, copy_no: usize, slot: usize) -> Resolution {
    let spell = ctx.target(0).object().expect("checked by copy_watch_resolve");
    let n = spell_target_reqs(g, spell).len();
    for s in slot..n {
        // Only slots the original actually targets are re-chosen; a declined
        // optional target stays declined on the copy.
        let copy = g.stack_targets(ctx.source)[copy_no].object().expect("copy exists");
        if g.stack_targets(copy).get(s).copied().unwrap_or(Target::None) == Target::None {
            continue;
        }
        if retarget_options(g, spell, s, ctx.controller).len() > 1 {
            return Resolution::NeedsChoice {
                player: ctx.controller,
                stage: (1000 * copy_no + s) as u16,
            };
        }
    }
    if copy_no < ctx.x as usize {
        return copy_watch_make(g, ctx, copy_no + 1);
    }
    Resolution::Done
}

/// The `choice_options` half of the shared copy-watch stages.
fn copy_watch_options(g: &Game, watcher: ObjId, stage: u16) -> Vec<Pick> {
    let Some(spell) = g.stack_targets(watcher).first().and_then(|t| t.object()) else {
        return vec![Pick::Decline];
    };
    let slot = (stage as usize) % 1000;
    retarget_options(g, spell, slot, g.controller(watcher))
}

/// The `resume` half: apply the pick to the copy's slot, continue the walk.
fn copy_watch_resume(g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
    let copy_no = (stage as usize) / 1000;
    let slot = (stage as usize) % 1000;
    let copy = g.stack_targets(ctx.source)[copy_no].object().expect("copy exists");
    match pick {
        Pick::Object(o) => {
            let mut t = g.stack_targets(copy);
            t[slot] = Target::Object(o);
            g.set_stack_targets(copy, &t);
        }
        Pick::Index(p) => {
            let mut t = g.stack_targets(copy);
            t[slot] = Target::Player(PlayerId(p));
            g.set_stack_targets(copy, &t);
        }
        Pick::Decline => {} // keep the copied target
    }
    copy_watch_slot(g, ctx, copy_no, slot + 1)
}

/// Ether: a blue mana rock whose last act arms "when you next cast an
/// instant or sorcery this turn, copy that spell".
struct Ether;

impl CardBehavior for Ether {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        let mut s = AbilitySpec::new("").tap().exile_self_cost();
        s.adds_mana = Some(Color::Blue);
        vec![s]
    }
    fn mana_ability_rider(&self, g: &mut Game, source: ObjId, _index: usize) {
        let card = g.objects.card[source.idx()];
        let p = g.controller(source);
        mtg_core::rules::arm_cast_watcher(g, card, p, 1);
    }
    fn cast_watch_matches(&self, g: &Game, _watcher: ObjId, spell: ObjId) -> bool {
        let ty = g.card(spell).types;
        ty.has(TypeSet::INSTANT) || ty.has(TypeSet::SORCERY)
    }
    fn resolve_cast_watch_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        copy_watch_resolve(g, ctx)
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        copy_watch_options(g, source, stage)
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        copy_watch_resume(g, ctx, stage, pick)
    }
}

/// Summon: G.F. Cerberus — surveil, then Double, then Triple.
struct SummonGfCerberus;

impl CardBehavior for SummonGfCerberus {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match ctx.x {
            1 => {
                if g.library(ctx.controller).is_empty() {
                    Resolution::Done
                } else {
                    Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
                }
            }
            n @ (2 | 3) => {
                let card = g.objects.card[source.idx()];
                // II copies once, III twice.
                mtg_core::rules::arm_cast_watcher(g, card, ctx.controller, (n - 1) as u16);
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn cast_watch_matches(&self, g: &Game, _watcher: ObjId, spell: ObjId) -> bool {
        let ty = g.card(spell).types;
        ty.has(TypeSet::INSTANT) || ty.has(TypeSet::SORCERY)
    }
    fn resolve_cast_watch_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        copy_watch_resolve(g, ctx)
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        if stage >= 1000 {
            copy_watch_options(g, source, stage)
        } else {
            surveil1_options(g, g.controller(source))
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        if stage >= 1000 {
            copy_watch_resume(g, ctx, stage, pick)
        } else {
            surveil1_apply(g, ctx.controller, pick);
            Resolution::Done
        }
    }
}

/// Summon: Fenrir — fetch a basic, then the next creature arrives grown,
/// then a card if your best creature is unmatched.
struct SummonFenrir;

impl CardBehavior for SummonFenrir {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match ctx.x {
            1 => {
                let any = g.library(ctx.controller).iter().any(|&o| {
                    g.card(o).supertypes.has(mtg_core::card::SuperTypes::BASIC)
                });
                if !any {
                    mtg_core::rules::shuffle_library(g, ctx.controller);
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            2 => {
                let card = g.objects.card[source.idx()];
                mtg_core::rules::arm_cast_watcher(g, card, ctx.controller, 0);
                Resolution::Done
            }
            3 => {
                // "Draw a card if you control the creature with the greatest
                // power or tied for the greatest power."
                let mine = g
                    .creatures_of(ctx.controller)
                    .map(|o| mtg_core::rules::derived_pt(g, o).0)
                    .max();
                let theirs = g
                    .creatures_of(ctx.controller.opponent())
                    .map(|o| mtg_core::rules::derived_pt(g, o).0)
                    .max();
                if let Some(m) = mine {
                    if theirs.is_none_or(|t| m >= t) {
                        mtg_core::rules::draw_card(g, ctx.controller);
                    }
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn cast_watch_matches(&self, g: &Game, _watcher: ObjId, spell: ObjId) -> bool {
        g.card(spell).types.has(TypeSet::CREATURE)
    }
    fn resolve_cast_watch_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        if let Some(spell) = ctx.target(0).object() {
            if g.zone_of(spell) == ZoneKind::Stack {
                let m = g.objects.turn_marks[spell.idx()];
                g.set_turn_marks(spell, m | mtg_core::rules::MARK_PLUS_ON_ENTER);
            }
        }
        Resolution::Done
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .library(p)
            .iter()
            .copied()
            .filter(|&o| g.card(o).supertypes.has(mtg_core::card::SuperTypes::BASIC))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, ctx.controller));
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            mtg_core::rules::shuffle_library(g, ctx.controller);
            mtg_core::rules::on_permanent_entered(g, o);
        } else {
            mtg_core::rules::shuffle_library(g, ctx.controller);
        }
        Resolution::Done
    }
}

/// Summon: Brynhildr — Chain exiles fuel playable on lore turns; Gestalt
/// Mode hastens the next summon.
struct SummonBrynhildr;

impl SummonBrynhildr {
    /// Cards chained under this saga (exiled-with, tracked in attached_to).
    fn chained(g: &Game, saga: ObjId) -> Vec<ObjId> {
        g.zone(ZoneKind::Exile, g.controller(saga))
            .iter()
            .copied()
            .filter(|&o| g.objects.attached_to[o.idx()] == saga)
            .collect()
    }
}

impl CardBehavior for SummonBrynhildr {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let p = ctx.controller;
        // Every chapter is "a turn you put a lore counter on this Saga":
        // the chained card is playable this turn (expiring at the end step
        // through the play-from-exile mark).
        for c in Self::chained(g, source) {
            mtg_core::rules::mark_playable_from_exile(g, c, p);
        }
        match ctx.x {
            1 => {
                // Chain — exile the top card, tracked to this saga.
                if let Some(&top) = g.library(p).last() {
                    let owner = g.objects.owner[top.idx()];
                    g.move_to_zone(top, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
                    g.set_attached_to(top, source);
                    mtg_core::rules::mark_playable_from_exile(g, top, p);
                }
            }
            2 | 3 => {
                let card = g.objects.card[source.idx()];
                mtg_core::rules::arm_cast_watcher(g, card, p, 0);
            }
            _ => {}
        }
        Resolution::Done
    }
    fn cast_watch_matches(&self, g: &Game, _watcher: ObjId, spell: ObjId) -> bool {
        g.card(spell).types.has(TypeSet::CREATURE)
    }
    fn resolve_cast_watch_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        if let Some(spell) = ctx.target(0).object() {
            if g.zone_of(spell) == ZoneKind::Stack {
                let m = g.objects.turn_marks[spell.idx()];
                g.set_turn_marks(spell, m | mtg_core::rules::MARK_HASTE_ON_ENTER);
            }
        }
        Resolution::Done
    }
}

/// Shambling Cie'th: casts echo into the graveyard — pay {B} and it claws
/// back to hand.
struct ShamblingCieth;

impl ShamblingCieth {
    fn payments(g: &Game, p: PlayerId) -> usize {
        let options = mtg_core::movegen::mana_options(g, p);
        let cost = mtg_core::mana::ManaCost::parse("{B}").unwrap();
        mtg_core::mana::ManaSolver::payments(&options, &cost, 4).len()
    }
}

impl CardBehavior for ShamblingCieth {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CastNoncreature
    }
    fn trigger_fires(
        &self,
        g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        // A graveyard ability: fires only from there.
        g.zone_of(source) == ZoneKind::Graveyard
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if g.zone_of(source) != ZoneKind::Graveyard || Self::payments(g, ctx.controller) == 0 {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let n = Self::payments(g, g.objects.owner[source.idx()]);
        let mut picks: Vec<Pick> = (0..n.min(u8::MAX as usize)).map(|i| Pick::Index(i as u8)).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let source = g.objects.ability_source[ctx.source.idx()];
        if let Pick::Index(i) = pick {
            let p = ctx.controller;
            let options = mtg_core::movegen::mana_options(g, p);
            let cost = mtg_core::mana::ManaCost::parse("{B}").unwrap();
            let payments = mtg_core::mana::ManaSolver::payments(&options, &cost, 4);
            if let Some(payment) = payments.get(i as usize) {
                let mut pool = g.players[p.idx()].pool;
                mtg_core::movegen::pay_taps(g, payment, &mut pool);
                let paid = pool.try_spend(&cost);
                debug_assert!(paid, "offered an unpayable return");
                g.set_pool(p, pool);
                if g.zone_of(source) == ZoneKind::Graveyard {
                    let owner = g.objects.owner[source.idx()];
                    mtg_core::rules::leave_graveyard(
                        g,
                        source,
                        mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner),
                    );
                }
            }
        }
        Resolution::Done
    }
}

/// The target requirements of an activated or triggered ability object on
/// the stack, for retargeting its copies.
fn ability_target_reqs(g: &Game, ability: ObjId) -> Vec<TargetRequirement> {
    let src = g.objects.ability_source[ability.idx()];
    let Some(b) = g.behaviors.get(g.card(ability).behavior) else {
        return Vec::new();
    };
    let raw = g.objects.ability_kind[ability.idx()];
    if raw >= mtg_core::rules::HAND_ACTIVATED_BASE {
        b.hand_abilities(g, src)
            .get((raw - mtg_core::rules::HAND_ACTIVATED_BASE) as usize)
            .map_or(Vec::new(), |s| s.targets.clone())
    } else if raw >= mtg_core::rules::ACTIVATED_BASE {
        b.abilities(g, src)
            .get((raw - mtg_core::rules::ACTIVATED_BASE) as usize)
            .map_or(Vec::new(), |s| s.targets.clone())
    } else if raw >= mtg_core::rules::TRIGGER_ENCODING_LIMIT {
        Vec::new() // the special kinds carry no re-choosable targets
    } else {
        match TriggerKind::from_u8(raw & 0x1F) {
            Some(kind) => b.trigger_targets_n(g, kind, raw >> 5, src),
            None => Vec::new(),
        }
    }
}

/// Gogo, Master of Mimicry: {X}{X}, {T} — mimic one of your abilities on
/// the stack X times. Stage encoding: 1000 * copy_number + slot; the
/// current copy rides in Gogo's own target slot 1 (X can be far more
/// copies than target slots, so only the one being retargeted is held).
struct GogoMasterOfMimicry;

fn copyable_own_ability(g: &Game, gogo: ObjId, t: ObjId) -> bool {
    g.has_flag(t, mtg_core::state::ObjFlags::IS_ABILITY)
        && g.controller(t) == g.controller(gogo)
        // "This ability can't be copied" — no Gogo feedback loops.
        && g.card(t).name != "Gogo, Master of Mimicry"
}

impl GogoMasterOfMimicry {
    fn make_copy(g: &mut Game, ctx: &ResolveCtx, copy_no: usize) -> Resolution {
        let Some(orig) = ctx.target(0).object() else {
            return Resolution::Done;
        };
        let c = mtg_core::rules::copy_ability(g, orig, ctx.controller);
        let t = g.stack_targets(ctx.source);
        g.set_stack_targets(ctx.source, &[t[0], Target::Object(c)]);
        Self::walk(g, ctx, copy_no, 0)
    }
    fn walk(g: &mut Game, ctx: &ResolveCtx, copy_no: usize, slot: usize) -> Resolution {
        let orig = ctx.target(0).object().expect("checked on entry");
        let n = ability_target_reqs(g, orig).len();
        let copy = g.stack_targets(ctx.source)[1].object().expect("copy in slot 1");
        for s in slot..n {
            if g.stack_targets(copy).get(s).copied().unwrap_or(Target::None) == Target::None {
                continue;
            }
            if ability_retarget_options(g, orig, s, ctx.controller).len() > 1 {
                return Resolution::NeedsChoice {
                    player: ctx.controller,
                    stage: (1000 * copy_no + s) as u16,
                };
            }
        }
        if copy_no < (ctx.x as usize).max(1) {
            return Self::make_copy(g, ctx, copy_no + 1);
        }
        Resolution::Done
    }
}

/// Retarget options for one slot of a copied ability: objects as picks,
/// players as indices, Decline keeps the copied target.
fn ability_retarget_options(g: &Game, ability: ObjId, slot: usize, chooser: PlayerId) -> Vec<Pick> {
    let reqs = ability_target_reqs(g, ability);
    let Some(req) = reqs.get(slot) else { return vec![Pick::Decline] };
    let src = g.objects.ability_source[ability.idx()];
    let b = g.behaviors.get(g.card(ability).behavior);
    let raw = g.objects.ability_kind[ability.idx()];
    let mut picks: Vec<Pick> = mtg_core::movegen::legal_targets_for(g, req, chooser)
        .into_iter()
        .filter(|t| {
            if raw < mtg_core::rules::TRIGGER_ENCODING_LIMIT {
                let kind = TriggerKind::from_u8(raw & 0x1F);
                b.zip(kind).is_none_or(|(b, k)| b.trigger_target_legal(g, k, src, slot, *t))
            } else {
                true
            }
        })
        .map(|t| match t {
            Target::Object(o) => Pick::Object(o),
            Target::Player(p) => Pick::Index(p.0),
            _ => Pick::Decline,
        })
        .collect();
    picks.push(Pick::Decline);
    picks
}

impl CardBehavior for GogoMasterOfMimicry {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        let mut s = AbilitySpec::new("").tap().x_cost(2, 1);
        s.targets = vec![TargetRequirement::new(TargetKind::SpellOnStack)];
        s.target_filters = vec![Some(copyable_own_ability)];
        vec![s]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        _index: usize,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let Some(orig) = ctx.target(0).object() else {
            return Resolution::Done;
        };
        if g.zone_of(orig) != ZoneKind::Stack {
            return Resolution::Done; // it resolved or was countered first
        }
        GogoMasterOfMimicry::make_copy(g, ctx, 1)
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        // `source` here is Gogo's ability object's source — Gogo himself —
        // so read the suspended ability off the stack for its targets.
        let Some((watcher, _, _)) = mtg_core::rules::pending_choice(g) else {
            return vec![Pick::Decline];
        };
        let Some(orig) = g.stack_targets(watcher).first().and_then(|t| t.object()) else {
            return vec![Pick::Decline];
        };
        let slot = (stage as usize) % 1000;
        ability_retarget_options(g, orig, slot, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let copy_no = (stage as usize) / 1000;
        let slot = (stage as usize) % 1000;
        let copy = g.stack_targets(ctx.source)[1].object().expect("copy in slot 1");
        match pick {
            Pick::Object(o) => {
                let mut t = g.stack_targets(copy);
                t[slot] = Target::Object(o);
                g.set_stack_targets(copy, &t);
            }
            Pick::Index(p) => {
                let mut t = g.stack_targets(copy);
                t[slot] = Target::Player(PlayerId(p));
                g.set_stack_targets(copy, &t);
            }
            Pick::Decline => {}
        }
        GogoMasterOfMimicry::walk(g, ctx, copy_no, slot + 1)
    }
}

/// Firion, Wild Rose Warrior: equipped creatures rush, and every real
/// Equipment arrival is met with a discounted loaner copy that the next
/// upkeep repossesses.
struct FirionWildRoseWarrior;

impl CardBehavior for FirionWildRoseWarrior {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        let equipped = g
            .battlefield()
            .iter()
            .any(|&e| g.objects.attached_to[e.idx()] == other && has_subtype(g, e, "Equipment"));
        if g.is_creature(other) && g.controller(other) == g.controller(self_obj) && equipped {
            Keywords::HASTE
        } else {
            Keywords::EMPTY
        }
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourArtifactEnters
    }
    fn trigger_fires(
        &self,
        g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        _source: ObjId,
        x: Option<u16>,
    ) -> bool {
        // "Whenever a nontoken Equipment you control enters."
        let Some(v) = x else { return false };
        let o = ObjId(v);
        has_subtype(g, o, "Equipment") && !g.has_flag(o, mtg_core::state::ObjFlags::TOKEN)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::YourArtifactEnters {
            return;
        }
        let entered = ObjId(ctx.x as u16);
        if !g.on_battlefield(entered) {
            return;
        }
        let card = g.objects.card[entered.idx()];
        let t = mtg_core::rules::token_copy(g, card, ctx.controller, false);
        g.add_flag(t, mtg_core::state::ObjFlags::EQUIP_DISCOUNT);
        g.add_flag(t, mtg_core::state::ObjFlags::SAC_AT_UPKEEP);
        mtg_core::rules::on_permanent_entered(g, t);
    }
}

// ------------------------------------------------------------------- auras

/// Sleep Magic: enchant creature; it comes in tapped, stays tapped, and the
/// spell breaks when the sleeper is disturbed.
struct SleepMagic;

impl CardBehavior for SleepMagic {
    fn enchants(&self) -> bool {
        true
    }
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::TookDamage)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        match kind {
            TriggerKind::TookDamage => {
                let a = g.objects.attached_to[source.idx()];
                a.is_some() && x == Some(a.0)
            }
            _ => true,
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                let a = g.objects.attached_to[source.idx()];
                if a.is_some() && g.on_battlefield(a) {
                    g.add_flag(a, mtg_core::state::ObjFlags::TAPPED);
                }
            }
            TriggerKind::TookDamage => {
                if g.on_battlefield(source) {
                    // "... sacrifice Sleep Magic."
                    mtg_core::rules::sacrifice_permanent(g, source);
                }
            }
            _ => {}
        }
    }
    fn prevents_untap(&self, g: &Game, self_obj: ObjId, o: ObjId) -> bool {
        g.objects.attached_to[self_obj.idx()] == o
    }
}

/// Stuck in Summoner's Sanctum: flash; enchant artifact or creature; the
/// subject neither untaps nor activates.
struct StuckInSummonersSanctum;

impl CardBehavior for StuckInSummonersSanctum {
    fn enchants(&self) -> bool {
        true
    }
    fn enchant_legal(&self, g: &Game, _self_obj: ObjId, target: ObjId) -> bool {
        g.is_creature(target) || g.card(target).types.has(TypeSet::ARTIFACT)
    }
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::ArtifactOrCreature)]
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            let a = g.objects.attached_to[source.idx()];
            if a.is_some() && g.on_battlefield(a) {
                g.add_flag(a, mtg_core::state::ObjFlags::TAPPED);
            }
        }
    }
    fn prevents_untap(&self, g: &Game, self_obj: ObjId, o: ObjId) -> bool {
        g.objects.attached_to[self_obj.idx()] == o
    }
    fn locks_abilities(&self, g: &Game, self_obj: ObjId, o: ObjId) -> bool {
        g.objects.attached_to[self_obj.idx()] == o
    }
}

/// Ride the Shoopuf: landfall feeds a counter to one of your creatures, and
/// seven mana turns the howdah itself into a 7/7 Beast — permanently.
struct RideTheShoopuf;

impl CardBehavior for RideTheShoopuf {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourLandEnters
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::YourLandEnters {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::YourLandEnters {
            if let Some(o) = ctx.target(0).object() {
                if g.on_battlefield(o) {
                    mtg_core::rules::put_plus_counters(g, o, 1);
                }
            }
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{5}{G}{G}")]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if !g.on_battlefield(source) {
            return;
        }
        // "Becomes a 7/7 Beast creature in addition to its other types" —
        // no duration: base P/T set (layer 7b) plus a permanent animation
        // flag and an in-addition type.
        g.set_base_power(source, 7);
        g.set_base_toughness(source, 7);
        g.set_subtype_override(source, g.db.find_subtype("Beast"));
        g.add_flag(source, mtg_core::state::ObjFlags::ANIMATED_PERM);
    }
}

// ------------------------------------------------------ replacement funnels

/// Quina, Qu Gourmet: every batch of tokens you make comes with a Frog on
/// the side, and Frogs are food for counters.
struct QuinaQuGourmet;

fn is_frog(g: &Game, o: ObjId) -> bool {
    g.is_creature(o) && has_subtype(g, o, "Frog")
}

impl CardBehavior for QuinaQuGourmet {
    fn bonus_token(
        &self,
        g: &Game,
        self_obj: ObjId,
        token_controller: PlayerId,
    ) -> Option<&'static str> {
        (g.controller(self_obj) == token_controller).then_some("Frog")
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}").sac_other(is_frog)]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
        }
    }
}

/// Ancient Adamantoise: the shell takes every hit meant for you and yours,
/// never heals, and cracks open into ten Treasures.
struct AncientAdamantoise;

impl CardBehavior for AncientAdamantoise {
    fn ward_cost(&self, _g: &Game, _self_obj: ObjId) -> Option<WardCost> {
        Some(WardCost::Mana(3))
    }
    fn redirect_damage(
        &self,
        g: &Game,
        self_obj: ObjId,
        victim_obj: Option<ObjId>,
        victim_player: Option<PlayerId>,
    ) -> Option<ObjId> {
        let me = g.controller(self_obj);
        let claims = match (victim_obj, victim_player) {
            (_, Some(p)) => p == me,
            (Some(o), _) => o != self_obj && g.controller(o) == me,
            _ => false,
        };
        claims.then_some(self_obj)
    }
    fn keeps_damage_at_cleanup(&self) -> bool {
        true
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Dies
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Dies {
            return;
        }
        // "Exile it and create ten tapped Treasure tokens."
        if g.zone_of(source) == ZoneKind::Graveyard {
            let owner = g.objects.owner[source.idx()];
            mtg_core::rules::leave_graveyard(
                g,
                source,
                mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner),
            );
        }
        let Some(card) = g.db.find_by_name("Treasure") else { return };
        for _ in 0..10 {
            let t = g.create_object(
                card,
                ctx.controller,
                mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, ctx.controller),
                true,
            );
            g.add_flag(t, mtg_core::state::ObjFlags::SUMMONING_SICK);
            g.add_flag(t, mtg_core::state::ObjFlags::TAPPED);
            mtg_core::rules::on_permanent_entered(g, t);
        }
        mtg_core::rules::token_event_bonus(g, ctx.controller);
    }
}

/// Lightning, Army of One: connecting staggers the defender — everything
/// hits them and theirs twice as hard until your next turn.
struct LightningArmyOfOne;

impl CardBehavior for LightningArmyOfOne {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        x == Some(source.0)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::CombatDamageToPlayer {
            // Two players: the one she connected with is the opponent.
            g.set_damage_doubled(ctx.controller.opponent(), true);
        }
    }
}

/// The Wandering Minstrel: towns wake up ready, gather crowds, and sing.
struct TheWanderingMinstrel;

fn towns(g: &Game, p: PlayerId) -> usize {
    g.permanents_of(p).filter(|&o| has_subtype(g, o, "Town")).count()
}

impl CardBehavior for TheWanderingMinstrel {
    fn lands_enter_untapped(&self, _g: &Game, _self_obj: ObjId) -> bool {
        true
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::BeginCombat
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::BeginCombat || towns(g, g.controller(source)) >= 5
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::BeginCombat && towns(g, g.controller(source)) >= 5 {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Elemental", count: 1, who: Scope::You },
            );
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{3}{W}{U}{B}{R}{G}")]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, source: ObjId, _ctx: &ResolveCtx) {
        let me = g.controller(source);
        let x = towns(g, me) as i16;
        let others: Vec<ObjId> =
            g.creatures_of(me).filter(|&o| o != source).collect();
        for o in others {
            g.pump_until_eot(o, x, x);
        }
    }
}

/// Absolute Virtue: uncounterable, unreachable — its keeper has protection
/// from each opponent.
struct AbsoluteVirtue;

impl CardBehavior for AbsoluteVirtue {
    fn grants_you_protection(&self, _g: &Game, _self_obj: ObjId) -> bool {
        true
    }
}

// --------------------------------------------- extra phases and turn-ending

/// Ultima: the board goes, and so does the rest of the turn (CR 728).
struct Ultima;

impl CardBehavior for Ultima {
    fn resolve(&self, g: &mut Game, _ctx: &ResolveCtx) {
        let doomed: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| g.is_creature(o) || g.card(o).types.has(TypeSet::ARTIFACT))
            .collect();
        for o in doomed {
            mtg_core::rules::destroy_permanent(g, o);
        }
        // "End the turn." The dies triggers just queued cease with the stack
        // (CR 728.1c), and Ultima itself is exiled rather than yarded.
        mtg_core::rules::end_the_turn(g);
    }
}

/// Y'shtola Rhul: her end step blinks one of your creatures and, the first
/// time each turn, plays the hour again.
struct YshtolaRhul;

impl CardBehavior for YshtolaRhul {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EndStep
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::EndStep || g.active == g.controller(source)
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EndStep {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EndStep {
            return;
        }
        if let Some(o) = ctx.target(0).object() {
            if g.on_battlefield(o) {
                // Exile, then return under its owner's control: the zone
                // trip strips battlefield state, and re-entering re-fires
                // enter triggers.
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner));
                g.set_controller(o, owner);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                mtg_core::rules::on_permanent_entered(g, o);
            }
        }
        if g.end_steps_this_turn == 1 {
            let n = g.extra_end_steps;
            g.set_extra_end_steps(n + 1);
        }
    }
}

/// Genji Glove: the first combat is never the last.
struct GenjiGlove {
    inner: Equipment,
}

impl CardBehavior for GenjiGlove {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.inner.resolve_activated(g, index, source, ctx);
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.inner.static_pt_bonus(g, self_obj, other)
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        self.inner.static_keyword_grant(g, self_obj, other)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        if kind != TriggerKind::Attacks || g.combats_this_turn != 1 {
            return; // "if it's the first combat phase of the turn"
        }
        let bearer = g.objects.attached_to[source.idx()];
        if bearer.is_some() && g.on_battlefield(bearer) {
            mtg_core::rules::untap(g, bearer);
        }
        let n = g.extra_combats;
        g.set_extra_combats(n + 1);
    }
}

/// Balthier and Fran: the sky pirates tune every Vehicle, and one they
/// crew themselves can buy the party another round.
struct BalthierAndFran;

impl CardBehavior for BalthierAndFran {
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if g.controller(other) == g.controller(self_obj) && has_subtype(g, other, "Vehicle") {
            (1, 1)
        } else {
            (0, 0)
        }
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if g.controller(other) == g.controller(self_obj) && has_subtype(g, other, "Vehicle") {
            Keywords::VIGILANCE.union(Keywords::REACH)
        } else {
            Keywords::EMPTY
        }
    }
    fn marks_crew(&self, _g: &Game, self_obj: ObjId, crewer: ObjId) -> bool {
        crewer == self_obj
    }
    fn attacks_watcher(&self, g: &Game, self_obj: ObjId, attacker: ObjId) -> bool {
        g.controller(attacker) == g.controller(self_obj)
            && has_subtype(g, attacker, "Vehicle")
            && g.has_flag(attacker, mtg_core::state::ObjFlags::CREW_MARKED)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        _source: ObjId,
        x: Option<u16>,
    ) -> bool {
        if kind != TriggerKind::Attacks {
            return true;
        }
        // Fires only as the third-party watcher (payload = the Vehicle), on
        // the first combat of the turn; their own attacks carry no payload.
        let Some(v) = x else { return false };
        g.combats_this_turn == 1
            && g.has_flag(ObjId(v), mtg_core::state::ObjFlags::CREW_MARKED)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Attacks {
            return Resolution::Done;
        }
        let options = mtg_core::movegen::mana_options(g, ctx.controller);
        let cost = mtg_core::mana::ManaCost::parse("{1}{R}{G}").unwrap();
        if mtg_core::mana::ManaSolver::payments(&options, &cost, 4).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let options = mtg_core::movegen::mana_options(g, g.controller(source));
        let cost = mtg_core::mana::ManaCost::parse("{1}{R}{G}").unwrap();
        let n = mtg_core::mana::ManaSolver::payments(&options, &cost, 4).len();
        let mut picks: Vec<Pick> =
            (0..n.min(u8::MAX as usize)).map(|i| Pick::Index(i as u8)).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Index(i) = pick {
            let p = ctx.controller;
            let options = mtg_core::movegen::mana_options(g, p);
            let cost = mtg_core::mana::ManaCost::parse("{1}{R}{G}").unwrap();
            let payments = mtg_core::mana::ManaSolver::payments(&options, &cost, 4);
            if let Some(payment) = payments.get(i as usize) {
                let mut pool = g.players[p.idx()].pool;
                mtg_core::movegen::pay_taps(g, payment, &mut pool);
                let paid = pool.try_spend(&cost);
                debug_assert!(paid, "offered an unpayable extra combat");
                g.set_pool(p, pool);
                let n = g.extra_combats;
                g.set_extra_combats(n + 1);
            }
        }
        Resolution::Done
    }
}

/// Magitek Scythe: a test of your reflexes — it leaps onto a creature and
/// paints a target on it.
struct MagitekScythe {
    inner: Equipment,
}

impl CardBehavior for MagitekScythe {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.inner.resolve_activated(g, index, source, ctx);
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.inner.static_pt_bonus(g, self_obj, other)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Creature).yours().optional()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        let Some(t) = ctx.target(0).object() else { return };
        if !g.on_battlefield(t) || !g.on_battlefield(source) {
            return;
        }
        g.set_attached_to(source, t);
        g.grant_keywords_until_eot(t, Keywords::FIRST_STRIKE);
        g.add_flag(t, mtg_core::state::ObjFlags::MUST_BE_BLOCKED);
    }
}

/// The Masamune: the wielder charges in front — first strike, a demand to
/// be answered — and every death rings twice for it.
struct TheMasamune {
    inner: Equipment,
}

impl CardBehavior for TheMasamune {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.inner.resolve_activated(g, index, source, ctx);
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if g.objects.attached_to[self_obj.idx()] == other
            && g.has_flag(other, mtg_core::state::ObjFlags::ATTACKING)
        {
            Keywords::FIRST_STRIKE
        } else {
            Keywords::EMPTY
        }
    }
    fn attacker_must_be_blocked(&self, g: &Game, self_obj: ObjId, attacker: ObjId) -> bool {
        g.objects.attached_to[self_obj.idx()] == attacker
            && g.has_flag(attacker, mtg_core::state::ObjFlags::ATTACKING)
    }
    fn extra_trigger_copies(
        &self,
        g: &Game,
        self_obj: ObjId,
        source: ObjId,
        kind: TriggerKind,
        _x: Option<u16>,
    ) -> u8 {
        // "If a creature dying causes a triggered ability of this creature
        // to trigger, that ability triggers an additional time." (No emblems
        // exist in this engine, so that clause of the card is unreachable.)
        let dies_kind = matches!(kind, TriggerKind::Dies | TriggerKind::SomethingDied);
        (dies_kind && g.objects.attached_to[self_obj.idx()] == source) as u8
    }
}

// ------------------------------------------------ casts during resolutions

use mtg_core::movegen::CastGrant;

/// Picks for "you may cast <card> as part of this resolution" — one index
/// per legal (mode, payment, targets) combination, plus Decline.
fn resolution_cast_picks(g: &Game, card: ObjId, p: PlayerId, grant: CastGrant) -> Vec<Pick> {
    let n = mtg_core::movegen::casts_of_card(g, card, p, grant).len();
    let mut picks: Vec<Pick> =
        (0..n.min(u8::MAX as usize)).map(|i| Pick::Index(i as u8)).collect();
    picks.push(Pick::Decline);
    picks
}

/// Apply pick `i` of the same enumeration. Returns false on Decline or a
/// stale index.
fn resolution_cast_apply(g: &mut Game, card: ObjId, p: PlayerId, grant: CastGrant, i: u8) -> bool {
    let acts = mtg_core::movegen::casts_of_card(g, card, p, grant);
    if let Some(mtg_core::movegen::Action::CastSpell {
        card, payment, targets, mode, x, cost_object,
    }) = acts.get(i as usize)
    {
        mtg_core::movegen::perform_cast(
            g, p, *card, payment, targets, *mode, *x, *cost_object, Some(grant),
        );
        true
    } else {
        false
    }
}

fn is_instant_or_sorcery(g: &Game, o: ObjId) -> bool {
    let ty = g.card(o).types;
    ty.has(TypeSet::INSTANT) || ty.has(TypeSet::SORCERY)
}

/// Quistis Trepe: Blue Magic — replay someone's instant or sorcery out of
/// a graveyard on entry, colors optional, exile guaranteed.
struct QuistisTrepe;

const QUISTIS_GRANT: CastGrant = CastGrant { free: false, any_color: true, exile_after: true };

impl CardBehavior for QuistisTrepe {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).optional()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::EntersBattlefield {
            return true;
        }
        matches!(t, Target::Object(o) if is_instant_or_sorcery(g, o))
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let Some(o) = ctx.target(0).object() else {
            return Resolution::Done;
        };
        if g.zone_of(o) != ZoneKind::Graveyard
            || mtg_core::movegen::casts_of_card(g, o, ctx.controller, QUISTIS_GRANT).is_empty()
        {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        let Some((watcher, _, _)) = mtg_core::rules::pending_choice(g) else {
            return vec![Pick::Decline];
        };
        let Some(o) = g.stack_targets(watcher).first().and_then(|t| t.object()) else {
            return vec![Pick::Decline];
        };
        resolution_cast_picks(g, o, g.controller(watcher), QUISTIS_GRANT)
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let (Pick::Index(i), Some(o)) = (pick, ctx.target(0).object()) {
            resolution_cast_apply(g, o, ctx.controller, QUISTIS_GRANT, i);
        }
        Resolution::Done
    }
}

/// Seifer Almasy: lone attackers cut twice, and Fire Cross replays a cheap
/// spell from your graveyard for free when he connects.
struct SeiferAlmasy;

const SEIFER_GRANT: CastGrant = CastGrant { free: true, any_color: false, exile_after: true };

impl CardBehavior for SeiferAlmasy {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YouAttack | TriggerKind::CombatDamageToPlayer)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        match kind {
            TriggerKind::YouAttack => {
                g.battlefield()
                    .iter()
                    .filter(|&&o| g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING))
                    .count()
                    == 1
            }
            TriggerKind::CombatDamageToPlayer => x == Some(source.0),
            _ => true,
        }
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::CombatDamageToPlayer {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::CombatDamageToPlayer {
            return true;
        }
        matches!(t, Target::Object(o)
            if is_instant_or_sorcery(g, o) && g.card(o).mana_cost.mana_value() <= 3)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::YouAttack => {
                let attackers: Vec<ObjId> = g
                    .battlefield()
                    .iter()
                    .copied()
                    .filter(|&o| g.has_flag(o, mtg_core::state::ObjFlags::ATTACKING))
                    .collect();
                if let [lone] = attackers.as_slice() {
                    g.grant_keywords_until_eot(*lone, Keywords::DOUBLE_STRIKE);
                }
                Resolution::Done
            }
            TriggerKind::CombatDamageToPlayer => {
                let Some(o) = ctx.target(0).object() else {
                    return Resolution::Done;
                };
                if g.zone_of(o) != ZoneKind::Graveyard {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        let Some((watcher, _, _)) = mtg_core::rules::pending_choice(g) else {
            return vec![Pick::Decline];
        };
        let Some(o) = g.stack_targets(watcher).first().and_then(|t| t.object()) else {
            return vec![Pick::Decline];
        };
        resolution_cast_picks(g, o, g.controller(watcher), SEIFER_GRANT)
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let (Pick::Index(i), Some(o)) = (pick, ctx.target(0).object()) {
            resolution_cast_apply(g, o, ctx.controller, SEIFER_GRANT, i);
        }
        Resolution::Done
    }
}

/// Vaan, Street Thief: his crew's connects steal the top of the victim's
/// library — cast it now or fence it for a Treasure — and casting what you
/// don't own emboldens every Scout, Pirate, and Rogue you run.
struct VaanStreetThief;

const VAAN_GRANT: CastGrant = CastGrant { free: false, any_color: false, exile_after: false };

fn is_vaan_crew(g: &Game, o: ObjId) -> bool {
    has_subtype(g, o, "Scout") || has_subtype(g, o, "Pirate") || has_subtype(g, o, "Rogue")
}

impl CardBehavior for VaanStreetThief {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::CombatDamageToPlayer | TriggerKind::YouCastUnowned)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        if kind != TriggerKind::CombatDamageToPlayer {
            return true;
        }
        let Some(v) = x else { return false };
        let dealer = ObjId(v);
        if g.controller(dealer) != g.controller(source) || !is_vaan_crew(g, dealer) {
            return false;
        }
        // "One or more ... deal combat damage" is one event: a second
        // qualifying dealer in the same damage batch is folded into the
        // trigger already pending.
        let me = g.controller(source);
        !g.zone(ZoneKind::PendingTrigger, me).iter().any(|&t| {
            g.objects.card[t.idx()] == g.objects.card[source.idx()]
                && g.objects.ability_kind[t.idx()] & 0x1F
                    == TriggerKind::CombatDamageToPlayer as u8
        })
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::YouCastUnowned => {
                let crew: Vec<ObjId> = g
                    .permanents_of(ctx.controller)
                    .filter(|&o| is_vaan_crew(g, o))
                    .collect();
                for o in crew {
                    mtg_core::rules::put_plus_counters(g, o, 1);
                }
                Resolution::Done
            }
            TriggerKind::CombatDamageToPlayer => {
                let victim = ctx.controller.opponent();
                let Some(&top) = g.library(victim).last() else {
                    return Resolution::Done;
                };
                let owner = g.objects.owner[top.idx()];
                g.move_to_zone(top, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
                // Remember the loot in the watcher's own target slot.
                g.set_stack_targets(ctx.source, &[Target::Object(top)]);
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        let Some((watcher, _, _)) = mtg_core::rules::pending_choice(g) else {
            return vec![Pick::Decline];
        };
        let Some(o) = g.stack_targets(watcher).first().and_then(|t| t.object()) else {
            return vec![Pick::Decline];
        };
        resolution_cast_picks(g, o, g.controller(watcher), VAAN_GRANT)
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let loot = g.stack_targets(ctx.source).first().and_then(|t| t.object());
        let cast = match (pick, loot) {
            (Pick::Index(i), Some(o)) => {
                resolution_cast_apply(g, o, ctx.controller, VAAN_GRANT, i)
            }
            _ => false,
        };
        if !cast {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You },
            );
        }
        Resolution::Done
    }
}

/// Buster Sword: the bearer's connects draw a card and swing the sword's
/// weight in free spellwork from your hand.
struct BusterSword {
    inner: Equipment,
}

const BUSTER_GRANT: CastGrant = CastGrant { free: true, any_color: false, exile_after: false };

impl BusterSword {
    /// Flattened (card, cast-option) list for hand cards within the damage
    /// budget — recomputed identically at options and resume time.
    fn hand_casts(g: &Game, p: PlayerId, max_mv: u8) -> Vec<(ObjId, usize)> {
        let mut out = Vec::new();
        let hand: Vec<ObjId> = g.hand(p).to_vec();
        for o in hand {
            if g.card(o).mana_cost.mana_value() > max_mv {
                continue;
            }
            let n = mtg_core::movegen::casts_of_card(g, o, p, BUSTER_GRANT).len();
            for i in 0..n {
                out.push((o, i));
            }
        }
        out
    }
}

impl CardBehavior for BusterSword {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        self.inner.abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        self.inner.resolve_activated(g, index, source, ctx);
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        self.inner.static_pt_bonus(g, self_obj, other)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::CombatDamageToPlayer
            || (g.objects.attached_to[source.idx()].is_some()
                && x == Some(g.objects.attached_to[source.idx()].0))
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        mtg_core::rules::draw_card(g, ctx.controller);
        let budget = g.objects.combat_order[ctx.source.idx()];
        if budget == 0 || Self::hand_casts(g, ctx.controller, budget).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        let Some((watcher, _, _)) = mtg_core::rules::pending_choice(g) else {
            return vec![Pick::Decline];
        };
        let budget = g.objects.combat_order[watcher.idx()];
        let n = BusterSword::hand_casts(g, g.controller(watcher), budget).len();
        let mut picks: Vec<Pick> =
            (0..n.min(u8::MAX as usize)).map(|i| Pick::Index(i as u8)).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Index(i) = pick {
            let budget = g.objects.combat_order[ctx.source.idx()];
            if let Some(&(card, opt)) =
                BusterSword::hand_casts(g, ctx.controller, budget).get(i as usize)
            {
                let acts = mtg_core::movegen::casts_of_card(g, card, ctx.controller, BUSTER_GRANT);
                if let Some(mtg_core::movegen::Action::CastSpell {
                    card, payment, targets, mode, x, cost_object,
                }) = acts.get(opt)
                {
                    mtg_core::movegen::perform_cast(
                        g,
                        ctx.controller,
                        *card,
                        payment,
                        targets,
                        *mode,
                        *x,
                        *cost_object,
                        Some(BUSTER_GRANT),
                    );
                }
            }
        }
        Resolution::Done
    }
}

// -------------------------------------------------------- exile play grants

/// Reno and Rude: their connects lift the top of the victim's deck, and a
/// body or a trinket fences it into playability, colors no object.
struct RenoAndRude;

fn is_creature_or_artifact_other(g: &Game, o: ObjId) -> bool {
    g.is_creature(o) || g.card(o).types.has(TypeSet::ARTIFACT)
}

impl CardBehavior for RenoAndRude {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        x == Some(source.0)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let victim = ctx.controller.opponent();
        let Some(&top) = g.library(victim).last() else {
            return Resolution::Done;
        };
        let owner = g.objects.owner[top.idx()];
        g.move_to_zone(top, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        g.set_stack_targets(ctx.source, &[Target::Object(top)]);
        let src = g.objects.ability_source[ctx.source.idx()];
        let any_fodder = g
            .permanents_of(ctx.controller)
            .any(|o| o != src && is_creature_or_artifact_other(g, o));
        if !any_fodder {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .permanents_of(p)
            .filter(|&o| o != source && is_creature_or_artifact_other(g, o))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(fodder) = pick {
            if g.on_battlefield(fodder) {
                mtg_core::rules::sacrifice_permanent(g, fodder);
                if let Some(loot) = g.stack_targets(ctx.source).first().and_then(|t| t.object()) {
                    if g.zone_of(loot) == ZoneKind::Exile {
                        mtg_core::rules::mark_playable_from_exile_with(
                            g,
                            loot,
                            ctx.controller,
                            false,
                            true, // mana of any type
                        );
                    }
                }
            }
        }
        Resolution::Done
    }
}

/// Triple Triad: every upkeep both players ante their top card; you play
/// yours for free, and theirs too when yours outranks it.
struct TripleTriad;

impl CardBehavior for TripleTriad {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Upkeep
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::Upkeep || g.active == g.controller(source)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Upkeep {
            return;
        }
        let me = ctx.controller;
        let opp = me.opponent();
        let mine = g.library(me).last().copied();
        let theirs = g.library(opp).last().copied();
        for card in [mine, theirs].into_iter().flatten() {
            let owner = g.objects.owner[card.idx()];
            g.move_to_zone(card, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        }
        if let Some(m) = mine {
            mtg_core::rules::mark_playable_from_exile_with(g, m, me, true, false);
            if let Some(t) = theirs {
                // "Each other card exiled this way with lesser mana value
                // than it."
                if g.card(t).mana_cost.mana_value() < g.card(m).mana_cost.mana_value() {
                    mtg_core::rules::mark_playable_from_exile_with(g, t, me, true, false);
                }
            }
        }
    }
}

/// Clive's Hideaway: hides one of your top four at arrival, and a court of
/// four legends unlocks it for nothing.
struct ClivesHideaway;

impl CardBehavior for ClivesHideaway {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let w = g.library(ctx.controller).len().min(4);
        if w == 0 {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: w as u16 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        top_n(g, g.controller(source), stage as usize).into_iter().map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        let mut w = stage as usize;
        if let Pick::Object(o) = pick {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
            // Hidden away with this land (face down is unrepresented — the
            // engine is perfect-information throughout).
            let land = g.objects.ability_source[ctx.source.idx()];
            g.set_attached_to(o, land);
            w -= 1;
        }
        mtg_core::rules::bottom_in_random_order(g, p, w);
        Resolution::Done
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{2}").tap()]
    }
    fn resolve_activated(&self, g: &mut Game, _index: usize, source: ObjId, ctx: &ResolveCtx) {
        // "You may play the exiled card without paying its mana cost if you
        // control four or more legendary creatures" — checked as the
        // ability resolves.
        let legends = g
            .creatures_of(ctx.controller)
            .filter(|&o| g.card(o).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY))
            .count();
        if legends < 4 {
            return;
        }
        let hidden: Vec<ObjId> = g
            .zone(ZoneKind::Exile, PlayerId::P0)
            .iter()
            .chain(g.zone(ZoneKind::Exile, PlayerId::P1))
            .copied()
            .filter(|&o| g.objects.attached_to[o.idx()] == source)
            .collect();
        for o in hidden {
            mtg_core::rules::mark_playable_from_exile_with(g, o, ctx.controller, true, false);
        }
    }
}

/// Lightning, Security Sergeant: her connects impound the top of your own
/// deck — released for as long as she stands guard.
struct LightningSecuritySergeant;

impl CardBehavior for LightningSecuritySergeant {
    fn grants_play_exiled_with(&self, _g: &Game, _self_obj: ObjId) -> bool {
        true
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        x == Some(source.0)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::CombatDamageToPlayer {
            return;
        }
        let Some(&top) = g.library(ctx.controller).last() else { return };
        let owner = g.objects.owner[top.idx()];
        g.move_to_zone(top, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        if g.on_battlefield(source) {
            g.set_attached_to(top, source);
        }
    }
}

/// Kain, Traitorous Dragoon: a lance for hire — he leaps for you, then
/// defects to whoever he struck, paying you out in cards, Treasures, and
/// blood.
struct KainTraitorousDragoon;

impl CardBehavior for KainTraitorousDragoon {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        // Jump — during your turn, Kain has flying.
        if other == self_obj && g.active == g.controller(self_obj) {
            Keywords::FLYING
        } else {
            Keywords::EMPTY
        }
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        _kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        x == Some(source.0)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::CombatDamageToPlayer {
            return;
        }
        let amt = g.objects.combat_order[ctx.source.idx()] as i32;
        let victim = ctx.controller.opponent();
        if !g.on_battlefield(source) {
            return;
        }
        mtg_core::rules::gain_control(g, source, victim, false);
        if g.controller(source) != victim {
            return; // "If they do" — the defection actually happened.
        }
        for _ in 0..amt {
            mtg_core::rules::draw_card(g, ctx.controller);
        }
        let Some(card) = g.db.find_by_name("Treasure") else { return };
        for _ in 0..amt {
            let t = mtg_core::rules::token_copy(g, card, ctx.controller, true);
            mtg_core::rules::on_permanent_entered(g, t);
        }
        mtg_core::rules::lose_life(g, ctx.controller, amt);
        mtg_core::rules::state_based_actions(g);
    }
}

// ------------------------------------------------- restricted + granted mana

/// Freya Crescent: Jump, and a lance-fund "{T}: Add {R}" that only buys
/// Equipment spells and equip activations.
struct FreyaCrescent;

impl CardBehavior for FreyaCrescent {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        // Jump — during your turn, Freya has flying.
        if other == self_obj && g.active == g.controller(self_obj) {
            Keywords::FLYING
        } else {
            Keywords::EMPTY
        }
    }
    fn has_restricted_mana(&self) -> bool {
        true
    }
    fn restricted_mana(
        &self,
        g: &Game,
        self_obj: ObjId,
        purpose: SpendPurpose,
    ) -> Option<mtg_core::mana::ManaOption> {
        let ok = match purpose {
            SpendPurpose::Cast(card) => has_subtype(g, card, "Equipment"),
            SpendPurpose::Ability { equip, .. } => equip,
        };
        ok.then_some(mtg_core::mana::ManaOption {
            source: self_obj,
            produces: mtg_core::mana::ColorSet::of(Color::Red),
            amount: 1,
            colorless: false,
        })
    }
}

/// Cargo Ship: Crew 1 (flying and vigilance are data), and hold-space
/// "{T}: Add {C}" that only pays for artifact spells and abilities of
/// artifact sources.
struct CargoShip;

impl CardBehavior for CargoShip {
    fn crew_cost(&self) -> u8 {
        1
    }
    fn has_restricted_mana(&self) -> bool {
        true
    }
    fn restricted_mana(
        &self,
        g: &Game,
        self_obj: ObjId,
        purpose: SpendPurpose,
    ) -> Option<mtg_core::mana::ManaOption> {
        let ok = match purpose {
            SpendPurpose::Cast(card) => g.card(card).types.has(TypeSet::ARTIFACT),
            SpendPurpose::Ability { source, .. } => g.card(source).types.has(TypeSet::ARTIFACT),
        };
        ok.then_some(mtg_core::mana::ManaOption {
            source: self_obj,
            produces: mtg_core::mana::ColorSet::EMPTY,
            amount: 1,
            colorless: true,
        })
    }
}

/// A Realm Reborn: other permanents you control have "{T}: Add one mana of
/// any color."
struct ARealmReborn;

impl CardBehavior for ARealmReborn {
    fn grants_any_color_mana_to_others(&self) -> bool {
        true
    }
    fn grants_any_color_mana(&self, g: &Game, self_obj: ObjId, other: ObjId) -> bool {
        other != self_obj && g.controller(other) == g.controller(self_obj)
    }
}

// ------------------------------------- sacrifice watchers and edict choices

/// Matoya, Archon Elder: "Whenever you scry or surveil, draw a card."
struct MatoyaArchonElder;

impl CardBehavior for MatoyaArchonElder {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YouSurveil
    }
    fn resolve_trigger(&self, g: &mut Game, _kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        mtg_core::rules::draw_card(g, ctx.controller);
    }
}

/// Zodiark, Umbral God: an entry tithe of half of each player's non-God
/// creatures (their choice), and he grows on every sacrificed creature.
struct ZodiarkUmbralGod;

impl ZodiarkUmbralGod {
    /// Opponent's picks are staged at 100+remaining; the controller's at
    /// plain remaining. Chooser order collapses "each player" to
    /// controller-then-opponent; the counts are fixed up front and one
    /// player's picks cannot change the other's board, so the collapse is
    /// exact up to trigger-order interleaving.
    const OPP: u16 = 100;

    fn fodder(g: &Game, p: PlayerId) -> Vec<ObjId> {
        g.creatures_of(p).filter(|&o| !has_subtype(g, o, "God")).collect()
    }
}

impl CardBehavior for ZodiarkUmbralGod {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::CreatureSacrificed)
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        // "... sacrifices *another* creature."
        kind != TriggerKind::CreatureSacrificed || x != Some(source.0)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::CreatureSacrificed => {
                if g.on_battlefield(source) {
                    mtg_core::rules::put_plus_counters(g, source, 1);
                }
                Resolution::Done
            }
            TriggerKind::EntersBattlefield => {
                let me = ctx.controller;
                let mine = (Self::fodder(g, me).len() / 2) as u16;
                if mine > 0 {
                    return Resolution::NeedsChoice { player: me, stage: mine };
                }
                let theirs = (Self::fodder(g, me.opponent()).len() / 2) as u16;
                if theirs > 0 {
                    return Resolution::NeedsChoice {
                        player: me.opponent(),
                        stage: Self::OPP + theirs,
                    };
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let me = g.controller(source);
        let chooser = if stage >= Self::OPP { me.opponent() } else { me };
        Self::fodder(g, chooser).into_iter().map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let me = ctx.controller;
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                mtg_core::rules::sacrifice_permanent(g, o);
            }
        }
        let (chooser, left) = if stage >= Self::OPP {
            (me.opponent(), stage - Self::OPP - 1)
        } else {
            (me, stage - 1)
        };
        if left > 0 {
            let s = if chooser == me { left } else { Self::OPP + left };
            return Resolution::NeedsChoice { player: chooser, stage: s };
        }
        if chooser == me {
            let theirs = (Self::fodder(g, me.opponent()).len() / 2) as u16;
            if theirs > 0 {
                return Resolution::NeedsChoice {
                    player: me.opponent(),
                    stage: Self::OPP + theirs,
                };
            }
        }
        Resolution::Done
    }
}

/// Gaius van Baelsar: an entry edict, mode chosen by his controller — each
/// player sacrifices a creature token, a nontoken creature, or an
/// enchantment of their choice.
struct GaiusVanBaelsar;

impl GaiusVanBaelsar {
    /// Stage 0: the controller picks the mode. Stages 10+mode / 20+mode:
    /// controller's, then opponent's sacrifice pick. "Each player" is
    /// APNAP-simultaneous on paper; the collapse to
    /// controller-then-opponent sequential picks is documented — one
    /// player's pick cannot change what the other may pick here.
    const MINE: u16 = 10;
    const THEIRS: u16 = 20;

    fn qualifies(g: &Game, o: ObjId, mode: u16) -> bool {
        match mode {
            0 => g.is_creature(o) && g.has_flag(o, mtg_core::state::ObjFlags::TOKEN),
            1 => g.is_creature(o) && !g.has_flag(o, mtg_core::state::ObjFlags::TOKEN),
            _ => g.card(o).types.has(TypeSet::ENCHANTMENT),
        }
    }
    fn candidates(g: &Game, p: PlayerId, mode: u16) -> Vec<ObjId> {
        g.permanents_of(p).filter(|&o| Self::qualifies(g, o, mode)).collect()
    }
    fn next_after(g: &Game, me: PlayerId, done_mine: bool, mode: u16) -> Resolution {
        if !done_mine && !Self::candidates(g, me, mode).is_empty() {
            return Resolution::NeedsChoice { player: me, stage: Self::MINE + mode };
        }
        if !Self::candidates(g, me.opponent(), mode).is_empty() {
            return Resolution::NeedsChoice {
                player: me.opponent(),
                stage: Self::THEIRS + mode,
            };
        }
        Resolution::Done
    }
}

impl CardBehavior for GaiusVanBaelsar {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let _ = g;
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let me = g.controller(source);
        if stage == 0 {
            // The mode is the controller's choice even when a mode has no
            // candidates ("choose one" is unconstrained).
            return vec![Pick::Index(0), Pick::Index(1), Pick::Index(2)];
        }
        let (chooser, mode) = if stage >= Self::THEIRS {
            (me.opponent(), stage - Self::THEIRS)
        } else {
            (me, stage - Self::MINE)
        };
        Self::candidates(g, chooser, mode).into_iter().map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let me = ctx.controller;
        if stage == 0 {
            let Pick::Index(mode) = pick else { return Resolution::Done };
            return Self::next_after(g, me, false, mode as u16);
        }
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                mtg_core::rules::sacrifice_permanent(g, o);
            }
        }
        if stage >= Self::THEIRS {
            return Resolution::Done;
        }
        Self::next_after(g, me, true, stage - Self::MINE)
    }
}

/// Prishe's Wanderings: tutor a basic or Town onto the battlefield tapped,
/// with a reflexive +1/+1 counter for having searched at all.
struct PrishesWanderings;

impl PrishesWanderings {
    fn matches(g: &Game, o: ObjId) -> bool {
        let card = g.card(o);
        (card.types.has(TypeSet::LAND) && card.supertypes.has(mtg_core::card::SuperTypes::BASIC))
            || has_subtype(g, o, "Town")
    }
}

impl CardBehavior for PrishesWanderings {
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let _ = g;
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .zone(ZoneKind::Library, p)
            .iter()
            .copied()
            .filter(|&o| Self::matches(g, o))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // a search may fail to find
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        if let Pick::Object(o) = pick {
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p));
            g.set_controller(o, p);
            g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
            let ts = g.next_timestamp();
            g.set_obj_timestamp(o, ts);
            mtg_core::rules::on_permanent_entered(g, o);
        }
        mtg_core::rules::shuffle_library(g, p);
        // "When you search your library this way ..." — reflexive, fired
        // whether or not the search found anything (the search happened).
        mtg_core::rules::queue_trigger(g, ctx.source, TriggerKind::Reflexive, None);
        Resolution::Done
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Reflexive
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Reflexive {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Reflexive {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) {
                mtg_core::rules::put_plus_counters(g, t, 1);
            }
        }
    }
}

/// Weapons Vendor: an entry cantrip, and a combat-time fitting service —
/// pay {1} as the trigger resolves, and when you do, move an Equipment onto
/// a creature.
struct WeaponsVendor;

impl WeaponsVendor {
    fn payments(g: &Game, p: PlayerId) -> Vec<mtg_core::mana::Payment> {
        let options = mtg_core::movegen::mana_options(g, p);
        let cost = mtg_core::mana::ManaCost::parse("{1}").unwrap_or_default();
        mtg_core::mana::ManaSolver::payments(&options, &cost, 8)
    }
    fn controls_equipment(g: &Game, p: PlayerId) -> bool {
        g.permanents_of(p).any(|o| has_subtype(g, o, "Equipment"))
    }
}

impl CardBehavior for WeaponsVendor {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(
            kind,
            TriggerKind::EntersBattlefield | TriggerKind::BeginCombat | TriggerKind::Reflexive
        )
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        // Intervening "if you control an Equipment" (also re-checked on
        // resolution per CR 603.4).
        kind != TriggerKind::BeginCombat || Self::controls_equipment(g, g.controller(source))
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::EntersBattlefield => {
                mtg_core::rules::draw_card(g, ctx.controller);
                Resolution::Done
            }
            TriggerKind::BeginCombat => {
                if !Self::controls_equipment(g, ctx.controller)
                    || Self::payments(g, ctx.controller).is_empty()
                {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::Reflexive => {
                let (Some(eq), Some(cr)) = (ctx.target(0).object(), ctx.target(1).object())
                else {
                    return Resolution::Done;
                };
                if g.on_battlefield(eq) && g.on_battlefield(cr) {
                    g.set_attached_to(eq, cr);
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        // Pick::Index(0) declines; Index(i) commits payment i-1 of the
        // recomputed enumeration — sound because the game is frozen while
        // the resolution is suspended.
        let n = Self::payments(g, g.controller(source)).len();
        (0..=n).map(|i| Pick::Index(i as u8)).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        let Pick::Index(i) = pick else { return Resolution::Done };
        if i == 0 {
            return Resolution::Done; // "you may" — kept the coin
        }
        let payments = Self::payments(g, p);
        let Some(payment) = payments.get(i as usize - 1) else {
            return Resolution::Done;
        };
        let mut pool = g.players[p.idx()].pool;
        mtg_core::movegen::pay_taps(g, payment, &mut pool);
        let cost = mtg_core::mana::ManaCost::parse("{1}").unwrap_or_default();
        let paid = pool.try_spend(&cost);
        debug_assert!(paid, "offered an unpayable fitting fee");
        g.set_pool(p, pool);
        // "When you do, attach target Equipment you control to target
        // creature you control" — the reflexive trigger picks its targets
        // as it goes on the stack.
        let vendor = g.objects.ability_source[ctx.source.idx()];
        mtg_core::rules::queue_trigger(g, vendor, TriggerKind::Reflexive, None);
        Resolution::Done
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Reflexive {
            vec![
                TargetRequirement::new(TargetKind::Artifact).yours(),
                TargetRequirement::new(TargetKind::Creature).yours(),
            ]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::Reflexive || idx != 0 {
            return true;
        }
        t.object().is_some_and(|o| has_subtype(g, o, "Equipment"))
    }
}

// ------------------------------- linked exile, graveyard returns, stored picks

/// White Auracite: jails a nonland permanent until the crystal shatters
/// (the return runs in the state-based scan). The {T}: Add {W} is data.
struct WhiteAuracite;

impl CardBehavior for WhiteAuracite {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::NonlandPermanent).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        // If the crystal already left, the exile would immediately undo
        // itself (CR 610.3a) — collapse: don't exile at all.
        if !g.on_battlefield(source) {
            return;
        }
        let Some(t) = ctx.target(0).object() else { return };
        if !g.on_battlefield(t) {
            return;
        }
        let owner = g.objects.owner[t.idx()];
        g.move_to_zone(t, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        // Set after the zone-change strip: the link and the return bit.
        g.set_attached_to(t, source);
        g.set_x_value(t, mtg_core::rules::EXILE_RETURN_ON_LEAVE);
    }
}

/// Relentless X-ATM092: three-blocker floor, and it crawls back out of the
/// graveyard for {8}, tapped, with a finality counter.
struct RelentlessXAtm092;

impl CardBehavior for RelentlessXAtm092 {
    fn blockers_required(&self, _g: &Game, _self_obj: ObjId) -> usize {
        3
    }
    fn graveyard_abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{8}")]
    }
    fn resolve_graveyard_activated(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        _ctx: &ResolveCtx,
    ) {
        if index != 0 || g.zone_of(source) != ZoneKind::Graveyard {
            return; // left the graveyard before resolution — fizzle
        }
        let owner = g.objects.owner[source.idx()];
        mtg_core::rules::leave_graveyard(
            g,
            source,
            mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner),
        );
        g.set_controller(source, owner);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(source, ts);
        g.add_flag(source, mtg_core::state::ObjFlags::TAPPED);
        g.add_flag(source, mtg_core::state::ObjFlags::SUMMONING_SICK);
        // The finality counter: dies -> exile instead, permanently.
        g.add_counter_keywords(source, Keywords::EXILES_WHEN_DYING);
        mtg_core::rules::on_permanent_entered(g, source);
    }
}

/// Crossroads Village: "As it enters, choose a color" (collapsed to an
/// entry choice resolved immediately after; nothing can read the choice in
/// between). The color, stored 1-based in x_value, feeds a behavior-side
/// mana option.
struct CrossroadsVillage;

impl CardBehavior for CrossroadsVillage {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if !g.on_battlefield(source) {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        (0..5).map(Pick::Index).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let land = g.objects.ability_source[ctx.source.idx()];
        if let Pick::Index(i) = pick {
            if g.on_battlefield(land) {
                g.set_x_value(land, i as u16 + 1);
            }
        }
        Resolution::Done
    }
    fn behavior_mana_option(
        &self,
        g: &Game,
        self_obj: ObjId,
    ) -> Option<mtg_core::mana::ManaOption> {
        let v = g.objects.x_value[self_obj.idx()];
        if v == 0 || v > 5 {
            return None; // no color chosen (yet)
        }
        let color = mtg_core::mana::COLORS[v as usize - 1];
        Some(mtg_core::mana::ManaOption {
            source: self_obj,
            produces: mtg_core::mana::ColorSet::of(color),
            amount: 1,
            colorless: false,
        })
    }
}

/// Qutrub Forayer: entry choice — kill something already bloodied today,
/// or pick a graveyard clean (up to two cards, one yard).
struct QutrubForayer;

impl QutrubForayer {
    const PICK_KILL: u16 = 1;
    const PICK_YARD_A: u16 = 2;
    /// Stage 10+owner: second card, same graveyard as the first.
    const PICK_YARD_B: u16 = 10;

    fn bloodied(g: &Game, o: ObjId) -> bool {
        g.is_creature(o) && g.objects.damage[o.idx()] > 0
    }
    fn yard_cards(g: &Game, p: PlayerId) -> Vec<ObjId> {
        g.zone(ZoneKind::Graveyard, p).to_vec()
    }
}

impl CardBehavior for QutrubForayer {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let _ = g;
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, _source: ObjId, stage: u16) -> Vec<Pick> {
        match stage {
            0 => {
                // The mode requiring a target is only choosable when a
                // legal target exists (CR 601.2b via 603.3d, collapsed to
                // resolution time).
                let mut modes = Vec::new();
                if g.battlefield().iter().any(|&o| Self::bloodied(g, o)) {
                    modes.push(Pick::Index(0));
                }
                modes.push(Pick::Index(1));
                modes
            }
            Self::PICK_KILL => g
                .battlefield()
                .iter()
                .copied()
                .filter(|&o| Self::bloodied(g, o))
                .map(Pick::Object)
                .collect(),
            Self::PICK_YARD_A => {
                let mut picks: Vec<Pick> = Self::yard_cards(g, PlayerId::P0)
                    .into_iter()
                    .chain(Self::yard_cards(g, PlayerId::P1))
                    .map(Pick::Object)
                    .collect();
                picks.push(Pick::Decline); // "up to two"
                picks
            }
            s => {
                let yard = PlayerId(( s - Self::PICK_YARD_B) as u8);
                let mut picks: Vec<Pick> =
                    Self::yard_cards(g, yard).into_iter().map(Pick::Object).collect();
                picks.push(Pick::Decline);
                picks
            }
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        match stage {
            0 => match pick {
                Pick::Index(0) => Resolution::NeedsChoice { player: p, stage: Self::PICK_KILL },
                _ => Resolution::NeedsChoice { player: p, stage: Self::PICK_YARD_A },
            },
            Self::PICK_KILL => {
                if let Pick::Object(o) = pick {
                    if g.on_battlefield(o) {
                        mtg_core::rules::destroy_permanent(g, o);
                    }
                }
                Resolution::Done
            }
            Self::PICK_YARD_A => {
                let Pick::Object(o) = pick else { return Resolution::Done };
                let yard = g.objects.zone_player[o.idx()];
                let owner_zone = g.zone_of(o);
                if owner_zone != ZoneKind::Graveyard {
                    return Resolution::Done;
                }
                let owner = g.objects.owner[o.idx()];
                mtg_core::rules::leave_graveyard(
                    g,
                    o,
                    mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner),
                );
                // "From a single graveyard" — the second pick stays home.
                if Self::yard_cards(g, yard).is_empty() {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: p, stage: Self::PICK_YARD_B + yard.0 as u16 }
            }
            _ => {
                if let Pick::Object(o) = pick {
                    if g.zone_of(o) == ZoneKind::Graveyard {
                        let owner = g.objects.owner[o.idx()];
                        mtg_core::rules::leave_graveyard(
                            g,
                            o,
                            mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner),
                        );
                    }
                }
                Resolution::Done
            }
        }
    }
}

/// Cloud, Planet's Champion: an armed Cloud on the offensive turn is a
/// double-striking, indestructible problem — and his fitting fees are
/// subsidized.
struct CloudPlanetsChampion;

impl CloudPlanetsChampion {
    fn is_equipped(g: &Game, cloud: ObjId) -> bool {
        g.battlefield().iter().any(|&e| {
            g.objects.attached_to[e.idx()] == cloud && has_subtype(g, e, "Equipment")
        })
    }
}

impl CardBehavior for CloudPlanetsChampion {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        if other == self_obj
            && g.active == g.controller(self_obj)
            && Self::is_equipped(g, self_obj)
        {
            Keywords::DOUBLE_STRIKE.union(Keywords::INDESTRUCTIBLE)
        } else {
            Keywords::EMPTY
        }
    }
    fn equip_discount_for_target(&self, g: &Game, self_obj: ObjId, target: ObjId) -> u8 {
        // "Equip abilities YOU activate that target Cloud": the activator
        // is the equipment's controller, and equip only targets your own
        // creatures, so controller-of-Cloud is exactly the activator.
        let _ = g;
        if target == self_obj {
            2
        } else {
            0
        }
    }
}

// ------------------------- draw/cast watchers, donated counters, base power

/// Torgal, A Fine Hound: the pack rewards your first Human of the turn
/// with a counter per Dog and Wolf. The any-color tap is data.
struct TorgalAFineHound;

impl CardBehavior for TorgalAFineHound {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YouCastCreature
    }
    fn once_per_turn_trigger(&self, kind: TriggerKind) -> bool {
        // "Your first Human creature spell each turn" — the mark is only
        // consumed when the trigger actually fires, so a non-Human cast
        // does not spend it.
        kind == TriggerKind::YouCastCreature
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        _source: ObjId,
        x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::YouCastCreature
            || x.is_some_and(|id| has_subtype(g, ObjId(id), "Human"))
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::YouCastCreature {
            return;
        }
        let spell = ObjId(ctx.x as u16); // payload always set for this kind
        if g.zone_of(spell) != ZoneKind::Stack {
            return; // countered or already resolved — nothing to mark
        }
        let pack = g
            .permanents_of(ctx.controller)
            .filter(|&o| has_subtype(g, o, "Dog") || has_subtype(g, o, "Wolf"))
            .count();
        // "For each Dog and/or Wolf you control" — counted as the trigger
        // resolves (the entry replacement is armed here; a pack that
        // changes before the spell resolves is a documented collapse).
        if pack > 0 {
            let m = g.objects.turn_marks[spell.idx()];
            g.set_turn_marks(spell, m | mtg_core::rules::MARK_PLUS_ON_ENTER);
            g.set_combat_order(spell, pack.min(255) as u8);
        }
    }
}

/// Jenova, Ancient Calamity: seeds a Mutant with counters at each of your
/// combats, and pays out cards when your Mutants die on your turn.
struct JenovaAncientCalamity;

impl CardBehavior for JenovaAncientCalamity {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::BeginCombat | TriggerKind::SomethingDied)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        if kind != TriggerKind::SomethingDied {
            return true;
        }
        // "A Mutant you control ... during your turn." Controller survives
        // the death strip; Mutant-ness is re-checked at resolution from the
        // last-known stamp (the strip has erased a granted subtype by now).
        let me = g.controller(source);
        x.is_some_and(|id| {
            let dead = ObjId(id);
            dead != source && g.objects.controller[dead.idx()] == me && g.active == me
        })
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::BeginCombat {
            vec![TargetRequirement::new(TargetKind::Creature).optional()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        _g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        // "... on up to one OTHER target creature."
        kind != TriggerKind::BeginCombat || t.object() != Some(source)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::BeginCombat => {
                let Some(t) = ctx.target(0).object() else { return };
                if !g.on_battlefield(t) || !g.on_battlefield(source) {
                    return;
                }
                let (power, _) = mtg_core::rules::derived_pt(g, source);
                mtg_core::rules::put_plus_counters(g, t, power.max(0));
                // "Becomes a Mutant in addition to its other types" —
                // in-addition override (no SUBTYPE_REPLACES flag), permanent
                // for as long as it stays on the battlefield.
                if let Some(id) = g.db.find_subtype("Mutant") {
                    g.set_subtype_override(t, Some(id));
                }
            }
            TriggerKind::SomethingDied => {
                // Last-known information stamped on this trigger object:
                // combat_order = power, eot_toughness = subtype override.
                let power = g.objects.combat_order[ctx.source.idx()] as i32;
                let override_raw = g.objects.eot_toughness[ctx.source.idx()] as u16;
                let dead = ObjId(ctx.x as u16); // payload always set for this kind
                let mutant_id = g.db.find_subtype("Mutant");
                let printed = g.card(dead).subtypes.iter().any(|s| Some(*s) == mutant_id);
                let granted =
                    mutant_id.is_some_and(|id| override_raw == id.0 + 1);
                if !(printed || granted) {
                    return;
                }
                let me = g.objects.controller[source.idx()];
                for _ in 0..power {
                    mtg_core::rules::draw_card(g, me);
                }
            }
            _ => {}
        }
    }
}

/// Astrologian's Planisphere: a Job select star chart — the wielder turns
/// Wizard and grows on noncreature spells and on your third draw each turn.
struct AstrologiansPlanisphere;

impl AstrologiansPlanisphere {
    fn inner() -> Equipment {
        Equipment::job("{2}", (0, 0), "Wizard")
    }
    fn wielder(g: &Game, source: ObjId) -> Option<ObjId> {
        let to = g.objects.attached_to[source.idx()];
        (to.is_some() && g.on_battlefield(source) && g.on_battlefield(to) && g.is_creature(to))
            .then_some(to)
    }
}

impl CardBehavior for AstrologiansPlanisphere {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        Self::inner().abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        Self::inner().resolve_activated(g, index, source, ctx);
    }
    fn granted_subtypes(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Vec<mtg_core::card::SubtypeId> {
        Self::inner().granted_subtypes(g, self_obj, other)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(
            kind,
            TriggerKind::EntersBattlefield | TriggerKind::CastNoncreature | TriggerKind::ThirdDraw
        )
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        // The granted trigger only exists while a creature wields the
        // chart. ("You" is collapsed to the Equipment's controller — an
        // equipped enemy creature is out of scope for FIN boards.)
        kind == TriggerKind::EntersBattlefield || Self::wielder(g, source).is_some()
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                Self::inner().resolve_trigger(g, kind, source, ctx);
            }
            TriggerKind::CastNoncreature | TriggerKind::ThirdDraw => {
                if let Some(w) = Self::wielder(g, source) {
                    mtg_core::rules::put_plus_counters(g, w, 1);
                }
            }
            _ => {}
        }
    }
}

/// PuPu UFO: beams lands down from your hand, and its saucer's power dial
/// reads the Town census until end of turn.
struct PupuUfo;

impl CardBehavior for PupuUfo {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("").tap(), AbilitySpec::new("{3}")]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match index {
            0 => {
                let any_land = g
                    .hand(ctx.controller)
                    .iter()
                    .any(|&o| g.card(o).types.has(TypeSet::LAND));
                if !any_land {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            _ => {
                if !g.on_battlefield(source) {
                    return Resolution::Done;
                }
                // "Base power becomes the number of Towns you control":
                // its printed base is 0 and nothing else sets it, so pinning
                // the until-end-of-turn pump total to the census is exact —
                // unless something else eot-pumps the saucer the same turn
                // (documented collapse).
                let towns = g
                    .permanents_of(g.controller(source))
                    .filter(|&o| has_subtype(g, o, "Town"))
                    .count() as i16;
                let cur = g.objects.eot_power[source.idx()];
                g.pump_until_eot(source, towns - cur, 0);
                Resolution::Done
            }
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .hand(p)
            .iter()
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "you may"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.zone_of(o) == ZoneKind::Hand {
                let p = ctx.controller;
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p));
                g.set_controller(o, p);
                if g.card(o).enters_tapped {
                    g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                }
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                mtg_core::rules::on_permanent_entered(g, o);
            }
        }
        Resolution::Done
    }
}

/// Zack Fair: enters decorated, and goes out passing everything he has —
/// counters, blade, and a shield of indestructibility — to a brother in arms.
struct ZackFair;

impl CardBehavior for ZackFair {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, _ctx: &ResolveCtx) {
        // "Enters with a +1/+1 counter" — replacement collapsed to an
        // immediate entry trigger.
        if kind == TriggerKind::EntersBattlefield && g.on_battlefield(source) {
            mtg_core::rules::put_plus_counters(g, source, 1);
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{1}")
            .sac_self()
            .target(TargetRequirement::new(TargetKind::Creature).yours())]
    }
    fn on_activation_paid(&self, g: &mut Game, ability: ObjId, source: ObjId) {
        // Snapshot before state-based actions orphan it: the Equipment that
        // was attached to Zack. "An Equipment" is the controller's choice,
        // collapsed to the lowest object id. Stashed as id+1 (0 = none).
        let eq = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&e| g.objects.attached_to[e.idx()] == source && has_subtype(g, e, "Equipment"))
            .min();
        if let Some(e) = eq {
            g.set_eot_toughness(ability, e.0 as i16 + 1);
        }
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        let Some(t) = ctx.target(0).object() else { return };
        if !g.on_battlefield(t) {
            return;
        }
        g.grant_keywords_until_eot(t, Keywords::INDESTRUCTIBLE);
        // His counters, snapshotted at activation (combat_order stamp).
        let n = g.objects.combat_order[ctx.source.idx()] as i16;
        if n > 0 {
            mtg_core::rules::put_plus_counters(g, t, n);
        }
        // His blade, snapshotted before the orphan rule wiped the link.
        let stash = g.objects.eot_toughness[ctx.source.idx()];
        if stash > 0 {
            let eq = ObjId(stash as u16 - 1);
            if g.on_battlefield(eq) && has_subtype(g, eq, "Equipment") {
                g.set_attached_to(eq, t);
            }
        }
    }
}

// ---------------------- death watchers, saga tricks, one-or-more modality

/// Galuf's Final Act: a parting gift — the marked creature's death this
/// turn passes its power on as counters.
struct GalufsFinalAct;

impl CardBehavior for GalufsFinalAct {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(t) = ctx.target(0).object() else { return };
        if !g.on_battlefield(t) {
            return; // sole target gone: the spell fizzles (CR 608.2b)
        }
        g.pump_until_eot(t, 1, 0);
        // The granted dies-trigger lives as a floating command-zone watcher
        // keyed to the marked creature; it expires at cleanup with the
        // until-end-of-turn grant.
        let card = g.objects.card[ctx.source.idx()];
        mtg_core::rules::arm_death_watcher(g, card, ctx.controller, t);
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Reflexive
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Reflexive {
            // "... on up to one target creature."
            vec![TargetRequirement::new(TargetKind::Creature).optional()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Reflexive {
            return;
        }
        let Some(t) = ctx.target(0).object() else { return };
        if g.on_battlefield(t) && ctx.x > 0 {
            // Payload: the dead creature's last-known power.
            mtg_core::rules::put_plus_counters(g, t, ctx.x.min(i16::MAX as u32) as i16);
        }
    }
}

/// Eden, Seat of the Sanctum: mills for the archive, and can give itself
/// up to pull a permanent back. The {T}: Add {C} is data.
struct EdenSeatOfTheSanctum;

impl CardBehavior for EdenSeatOfTheSanctum {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{5}").tap()]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if index != 0 {
            return Resolution::Done;
        }
        mtg_core::rules::mill_cards(g, ctx.controller, 2);
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Decline, Pick::Index(1)] // "you may sacrifice this land"
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if pick != Pick::Index(1) {
            return Resolution::Done;
        }
        let land = g.objects.ability_source[ctx.source.idx()];
        if !g.on_battlefield(land) {
            return Resolution::Done;
        }
        mtg_core::rules::sacrifice_permanent(g, land);
        // "When you do, return another target permanent card from your
        // graveyard to your hand" — reflexive, targeted on the stack.
        mtg_core::rules::queue_trigger(g, ctx.source, TriggerKind::Reflexive, None);
        Resolution::Done
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Reflexive
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Reflexive {
            vec![TargetRequirement::new(TargetKind::CardInGraveyard).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::Reflexive {
            return true;
        }
        let Some(o) = t.object() else { return false };
        // "Another ... permanent card": not the sacrificed Eden itself.
        let eden = g.objects.ability_source[source.idx()];
        o != eden && g.card(o).types.is_permanent()
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Reflexive {
            return;
        }
        let Some(o) = ctx.target(0).object() else { return };
        if g.zone_of(o) == ZoneKind::Graveyard {
            let owner = g.objects.owner[o.idx()];
            mtg_core::rules::leave_graveyard(
                g,
                o,
                mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner),
            );
        }
    }
}

/// Rydia, Summoner of Mist: landfall loot, and a Summon that raises Sagas
/// from the graveyard at their exact price.
struct RydiaSummonerOfMist;

/// "Target Saga card with mana value K from your graveyard" — one static
/// filter per K (target filters are plain fn pointers).
macro_rules! saga_mv_filter {
    ($name:ident, $k:expr) => {
        fn $name(g: &Game, _src: ObjId, o: ObjId) -> bool {
            has_subtype(g, o, "Saga") && g.card(o).mana_cost.mana_value() == $k
        }
    };
}
saga_mv_filter!(saga_mv1, 1);
saga_mv_filter!(saga_mv2, 2);
saga_mv_filter!(saga_mv3, 3);
saga_mv_filter!(saga_mv4, 4);
saga_mv_filter!(saga_mv5, 5);
saga_mv_filter!(saga_mv6, 6);

impl CardBehavior for RydiaSummonerOfMist {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YourLandEnters
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::YourLandEnters || g.hand(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g.hand(p).iter().copied().map(Pick::Object).collect();
        picks.push(Pick::Decline); // "you may discard"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.zone_of(o) == ZoneKind::Hand {
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                mtg_core::rules::draw_card(g, ctx.controller);
            }
        }
        Resolution::Done
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        // Summon — {X}, {T}, sorcery: one spec per X the Sagas of this set
        // actually cost; a spec with no matching graveyard Saga produces no
        // target combination and so no action.
        let filters = [saga_mv1, saga_mv2, saga_mv3, saga_mv4, saga_mv5, saga_mv6];
        (0..6u8)
            .map(|i| {
                let mut s = AbilitySpec::new("").tap().sorcery().target_filtered(
                    TargetRequirement::new(TargetKind::CardInGraveyard).yours(),
                    filters[i as usize],
                );
                s.mana.generic = i + 1;
                s
            })
            .collect()
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        let Some(o) = ctx.target(0).object() else { return };
        let mv = index as u8 + 1;
        if g.zone_of(o) != ZoneKind::Graveyard
            || !has_subtype(g, o, "Saga")
            || g.card(o).mana_cost.mana_value() != mv
        {
            return; // left the graveyard (or a stale pairing): fizzle
        }
        let owner = g.objects.owner[o.idx()];
        mtg_core::rules::leave_graveyard(
            g,
            o,
            mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner),
        );
        g.set_controller(o, ctx.controller);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(o, ts);
        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        g.add_counter_keywords(o, Keywords::EXILES_WHEN_DYING); // finality
        g.grant_keywords_until_eot(o, Keywords::HASTE);
        mtg_core::rules::on_permanent_entered(g, o);
    }
}

/// Clash of the Eikons: choose one or more — a fight, a lore rewind, a
/// lore push. Mode index i encodes the chosen subset as bitmask i+1.
struct ClashOfTheEikons;

impl ClashOfTheEikons {
    fn is_your_saga(g: &Game, caster: PlayerId, o: ObjId) -> bool {
        g.on_battlefield(o) && g.controller(o) == caster && has_subtype(g, o, "Saga")
    }
    fn saga_req() -> TargetRequirement {
        TargetRequirement::new(TargetKind::Permanent).yours()
    }
    fn add_lore(g: &mut Game, saga: ObjId) {
        let lore = g.objects.x_value[saga.idx()] + 1;
        g.set_x_value(saga, lore);
        // Adding lore counters by effect DOES trigger chapter abilities
        // (only removal is exempt, per the card's own reminder text).
        let chapters = g
            .behaviors
            .clone()
            .get(g.card(saga).behavior)
            .map_or(0, |b| b.saga_chapters());
        if lore <= chapters as u16 {
            mtg_core::rules::queue_trigger(g, saga, TriggerKind::Chapter, Some(lore));
        }
    }
}

impl CardBehavior for ClashOfTheEikons {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        7 // every non-empty subset of the three lines, as bitmask mode+1
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, mode: u8) -> Vec<TargetRequirement> {
        let bits = mode + 1;
        let mut reqs = Vec::new();
        if bits & 1 != 0 {
            reqs.push(TargetRequirement::new(TargetKind::Creature).yours());
            reqs.push(TargetRequirement::new(TargetKind::Creature).opponent());
        }
        if bits & 2 != 0 {
            reqs.push(Self::saga_req());
        }
        if bits & 4 != 0 {
            reqs.push(Self::saga_req());
        }
        reqs
    }
    fn mode_target_legal(&self, g: &Game, source: ObjId, mode: u8, idx: usize, t: Target) -> bool {
        let bits = mode + 1;
        let saga_slots = if bits & 1 != 0 { 2 } else { 0 };
        if idx < saga_slots {
            return true; // the fight pair is fully typed by its requirements
        }
        let caster = g.objects.controller[source.idx()];
        t.object().is_some_and(|o| Self::is_your_saga(g, caster, o))
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let bits = g.spell_mode(ctx.source) + 1;
        let mut slot = 0usize;
        if bits & 1 != 0 {
            let (a, b) = (ctx.target(0).object(), ctx.target(1).object());
            slot = 2;
            if let (Some(mine), Some(theirs)) = (a, b) {
                if g.on_battlefield(mine) && g.on_battlefield(theirs) {
                    // A fight (CR 701.12): each deals damage equal to its
                    // power to the other, through the replacement funnel.
                    let pm = mtg_core::rules::derived_pt(g, mine).0.max(0) as i32;
                    let pt = mtg_core::rules::derived_pt(g, theirs).0.max(0) as i32;
                    let (vo, _, amt) =
                        mtg_core::rules::replace_damage(g, mine, Some(theirs), None, pm);
                    if let Some(v) = vo {
                        if g.on_battlefield(v) && amt > 0 {
                            g.add_damage(v, amt as u16);
                            mtg_core::rules::on_damage_dealt(g, v);
                        }
                    }
                    let (vo, _, amt) =
                        mtg_core::rules::replace_damage(g, theirs, Some(mine), None, pt);
                    if let Some(v) = vo {
                        if g.on_battlefield(v) && amt > 0 {
                            g.add_damage(v, amt as u16);
                            mtg_core::rules::on_damage_dealt(g, v);
                        }
                    }
                    mtg_core::rules::state_based_actions(g);
                }
            }
        }
        if bits & 2 != 0 {
            if let Some(saga) = ctx.target(slot as u8).object() {
                if Self::is_your_saga(g, ctx.controller, saga) {
                    let lore = g.objects.x_value[saga.idx()];
                    if lore > 0 {
                        g.set_x_value(saga, lore - 1);
                    }
                }
            }
            slot += 1;
        }
        if bits & 4 != 0 {
            // The fourth target of the all-three cast rides x_value as id+1
            // (the overflow slot); otherwise it sits in a normal column.
            let target = if slot >= 3 {
                (ctx.x > 0).then(|| ObjId(ctx.x as u16 - 1))
            } else {
                ctx.target(slot as u8).object()
            };
            if let Some(saga) = target {
                if Self::is_your_saga(g, ctx.controller, saga) {
                    Self::add_lore(g, saga);
                }
            }
        }
    }
}

/// Fang, Fearless l'Cie: feeds on the archive's traffic — cards leaving
/// your graveyard pay out a card and a point of blood, once a turn. (Her
/// meld line with Vanille is reminder text for a pairing this engine does
/// not model.)
struct FangFearlessLCie;

impl CardBehavior for FangFearlessLCie {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::LeftGraveyard
    }
    fn once_per_turn_trigger(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::LeftGraveyard
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::LeftGraveyard {
            return;
        }
        mtg_core::rules::draw_card(g, ctx.controller);
        mtg_core::rules::lose_life(g, ctx.controller, 1);
        mtg_core::rules::state_based_actions(g);
    }
}

// ----------------------------------------------------- sidequest transforms

/// Sidequest: Play Blitzball — combat pump every turn, and a championship
/// (6+ combat damage to one player) turns it into the World Champion.
struct SidequestPlayBlitzball;

impl CardBehavior for SidequestPlayBlitzball {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::BeginCombat | TriggerKind::EndCombat)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        // The EndCombat check has an intervening "if" (CR 603.4).
        kind != TriggerKind::EndCombat
            || {
                let _ = g.controller(source);
                [PlayerId::P0, PlayerId::P1]
                    .iter()
                    .any(|&p| g.players[p.idx()].combat_damage_taken_this_turn >= 6)
            }
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::BeginCombat {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::BeginCombat => {
                if let Some(t) = ctx.target(0).object() {
                    if g.on_battlefield(t) {
                        g.pump_until_eot(t, 2, 0);
                    }
                }
                Resolution::Done
            }
            TriggerKind::EndCombat => {
                let champion = [PlayerId::P0, PlayerId::P1]
                    .iter()
                    .any(|&p| g.players[p.idx()].combat_damage_taken_this_turn >= 6);
                if !champion || !g.on_battlefield(source) {
                    return Resolution::Done;
                }
                if g.creatures_of(ctx.controller).next().is_none() {
                    // Transform still happens; the attach finds nobody.
                    mtg_core::rules::transform(g, source);
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        g.creatures_of(g.controller(source)).map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let source = g.objects.ability_source[ctx.source.idx()];
        if !g.on_battlefield(source) {
            return Resolution::Done;
        }
        mtg_core::rules::transform(g, source);
        if let Pick::Object(t) = pick {
            if g.on_battlefield(t) && g.is_creature(t) {
                g.set_attached_to(source, t);
            }
        }
        Resolution::Done
    }
}

/// World Champion, Celestial Weapon: the transformed prize — +2/+0,
/// double strike, Equip {3}.
struct WorldChampionCelestialWeapon;

impl WorldChampionCelestialWeapon {
    fn inner() -> Equipment {
        let mut e = Equipment::plain("{3}", (2, 0));
        e.grants = Keywords::DOUBLE_STRIKE;
        e
    }
}

impl CardBehavior for WorldChampionCelestialWeapon {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        Self::inner().abilities(g, source)
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        Self::inner().resolve_activated(g, index, source, ctx);
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        Self::inner().static_pt_bonus(g, self_obj, other)
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        Self::inner().static_keyword_grant(g, self_obj, other)
    }
}

/// Sidequest: Raise a Chocobo — hatch a Bird, gather a flock of four, and
/// the enchantment becomes the Black Chocobo itself.
struct SidequestRaiseAChocobo;

impl CardBehavior for SidequestRaiseAChocobo {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::FirstMain)
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::FirstMain
            || g
                .creatures_of(g.controller(source))
                .filter(|&o| has_subtype(g, o, "Bird"))
                .count()
                >= 4
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                apply_effect(
                    g,
                    ctx,
                    &Effect::CreateToken { card_name: "Bird", count: 1, who: Scope::You },
                );
            }
            TriggerKind::FirstMain => {
                let flock = g
                    .creatures_of(ctx.controller)
                    .filter(|&o| has_subtype(g, o, "Bird"))
                    .count();
                if flock >= 4 && g.on_battlefield(source) {
                    mtg_core::rules::transform(g, source);
                    // "When this permanent transforms into Black Chocobo"
                    // — dispatched to the back face's behavior.
                    mtg_core::rules::queue_trigger(g, source, TriggerKind::Reflexive, None);
                }
            }
            _ => {}
        }
    }
}

/// Black Chocobo: arrives (by transformation) hunting a land, then leads
/// the flock on every landfall.
struct BlackChocobo;

impl CardBehavior for BlackChocobo {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::Reflexive | TriggerKind::YourLandEnters)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::Reflexive => {
                if g.zone(ZoneKind::Library, ctx.controller)
                    .iter()
                    .any(|&o| g.card(o).types.has(TypeSet::LAND))
                {
                    Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
                } else {
                    Resolution::Done
                }
            }
            TriggerKind::YourLandEnters => {
                let birds: Vec<ObjId> = g
                    .creatures_of(ctx.controller)
                    .filter(|&o| has_subtype(g, o, "Bird"))
                    .collect();
                for b in birds {
                    g.pump_until_eot(b, 1, 0);
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .zone(ZoneKind::Library, p)
            .iter()
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // a search may fail to find
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        if let Pick::Object(o) = pick {
            if g.zone_of(o) == ZoneKind::Library {
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, p));
                g.set_controller(o, p);
                g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                mtg_core::rules::on_permanent_entered(g, o);
            }
        }
        mtg_core::rules::shuffle_library(g, p);
        Resolution::Done
    }
}

/// Sidequest: Catch a Fish — an upkeep peek that can land dinner, a Food
/// token, and a campsite.
struct SidequestCatchAFish;

impl CardBehavior for SidequestCatchAFish {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Upkeep
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Upkeep || g.active != ctx.controller || !g.on_battlefield(source)
        {
            return Resolution::Done;
        }
        let Some(&top) = g.library(ctx.controller).last() else {
            return Resolution::Done;
        };
        let ty = g.card(top).types;
        if !(ty.has(TypeSet::ARTIFACT) || ty.has(TypeSet::CREATURE)) {
            return Resolution::Done; // looked, put it back — no fish today
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Decline, Pick::Index(1)] // "you may reveal it"
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if pick != Pick::Index(1) {
            return Resolution::Done;
        }
        let p = ctx.controller;
        let Some(&top) = g.library(p).last() else { return Resolution::Done };
        g.move_to_zone(top, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
        apply_effect(g, ctx, &Effect::CreateToken { card_name: "Food", count: 1, who: Scope::You });
        let source = g.objects.ability_source[ctx.source.idx()];
        if g.on_battlefield(source) {
            mtg_core::rules::transform(g, source);
        }
        Resolution::Done
    }
}

/// Cooking Campsite: the transformed shore — white mana (data) and a
/// sorcery-speed feast that fattens the whole board.
struct CookingCampsite;

impl CardBehavior for CookingCampsite {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{3}")
            .tap()
            .sorcery()
            .sac_other(|g, o| g.card(o).types.has(TypeSet::ARTIFACT))]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        let mine: Vec<ObjId> = g.creatures_of(ctx.controller).collect();
        for o in mine {
            mtg_core::rules::put_plus_counters(g, o, 1);
        }
    }
}

/// Sidequest: Hunt the Mark — a bounty board: an entry kill, Treasure for
/// every good hunting day, and at three Treasures the Mark itself appears.
struct SidequestHuntTheMark;

impl SidequestHuntTheMark {
    fn treasures(g: &Game, p: PlayerId) -> usize {
        g.permanents_of(p).filter(|&o| g.card(o).name == "Treasure").count()
    }
}

impl CardBehavior for SidequestHuntTheMark {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::EndStep)
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Creature).optional()] // "up to one"
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                if let Some(t) = ctx.target(0).object() {
                    if g.on_battlefield(t) {
                        mtg_core::rules::destroy_permanent(g, t);
                        mtg_core::rules::state_based_actions(g);
                    }
                }
            }
            TriggerKind::EndStep => {
                let me = ctx.controller;
                if g.active != me || !g.on_battlefield(source) {
                    return;
                }
                // "If a creature died under an opponent's control this turn."
                if g.players[me.opponent().idx()].creatures_lost_this_turn == 0 {
                    return;
                }
                apply_effect(
                    g,
                    ctx,
                    &Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You },
                );
                if Self::treasures(g, me) >= 3 && g.on_battlefield(source) {
                    mtg_core::rules::transform(g, source);
                }
            }
            _ => {}
        }
    }
}

/// Yiazmat, Ultimate Mark: the hunt's prize — feeds on your board to shrug
/// off anything, at the price of a rest.
struct YiazmatUltimateMark;

impl CardBehavior for YiazmatUltimateMark {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{1}{B}")
            .sac_other(|g, o| o != ObjId::NONE && (g.is_creature(o) || g.card(o).types.has(TypeSet::ARTIFACT)))]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index != 0 || !g.on_battlefield(source) {
            return;
        }
        g.grant_keywords_until_eot(source, Keywords::INDESTRUCTIBLE);
        g.add_flag(source, mtg_core::state::ObjFlags::TAPPED);
    }
}

// ------------------------------------------------------ legend DFC pairs

/// Vincent Valentine // Galian Beast: one struct for both faces. Vincent
/// grows on enemy deaths and may unleash the beast when he attacks; the
/// beast's death puts the man back on his feet, tapped.
struct VincentValentine;

impl CardBehavior for VincentValentine {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(
            kind,
            TriggerKind::SomethingDied | TriggerKind::Attacks | TriggerKind::Dies
        )
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        match kind {
            // "A creature an opponent controls dies."
            TriggerKind::SomethingDied => x.is_some_and(|id| {
                let dead = ObjId(id);
                dead != source
                    && g.card(dead).types.has(TypeSet::CREATURE)
                    && g.objects.controller[dead.idx()] != g.controller(source)
            }),
            _ => true,
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::SomethingDied => {
                if g.on_battlefield(source) {
                    // Last-known power rides the trigger's combat_order stamp.
                    let power = g.objects.combat_order[ctx.source.idx()] as i16;
                    if power > 0 {
                        mtg_core::rules::put_plus_counters(g, source, power);
                    }
                }
                Resolution::Done
            }
            TriggerKind::Attacks => {
                if !g.on_battlefield(source) || g.card(source).transforms_into.is_none() {
                    return Resolution::Done; // already the beast
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::Dies => {
                // "When GALIAN BEAST dies" — the corpse has reverted to the
                // front face; the face it died as rides the trigger's
                // eot_toughness stamp.
                let died_as = g.objects.eot_toughness[ctx.source.idx()] as u16;
                let galian = g.db.find_by_name("Galian Beast");
                if Some(died_as) != galian || g.zone_of(source) != ZoneKind::Graveyard {
                    return Resolution::Done;
                }
                let owner = g.objects.owner[source.idx()];
                mtg_core::rules::leave_graveyard(
                    g,
                    source,
                    mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner),
                );
                g.set_controller(source, owner);
                g.add_flag(source, mtg_core::state::ObjFlags::TAPPED);
                g.add_flag(source, mtg_core::state::ObjFlags::SUMMONING_SICK);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(source, ts);
                mtg_core::rules::on_permanent_entered(g, source);
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Decline, Pick::Index(1)] // "you may transform it"
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if pick == Pick::Index(1) {
            let source = g.objects.ability_source[ctx.source.idx()];
            if g.on_battlefield(source) {
                mtg_core::rules::transform(g, source);
            }
        }
        Resolution::Done
    }
}

/// Zenos yae Galvus: marks My First Friend on entry (a -2/-2 pall over
/// everyone else), and the friend's departure completes him.
struct ZenosYaeGalvus;

impl CardBehavior for ZenosYaeGalvus {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let any = g
            .creatures_of(ctx.controller.opponent())
            .next()
            .is_some();
        if !any || !g.on_battlefield(source) {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        g.creatures_of(g.controller(source).opponent()).map(Pick::Object).collect()
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        let zenos = g.objects.ability_source[ctx.source.idx()];
        let Pick::Object(friend) = pick else { return Resolution::Done };
        if g.on_battlefield(zenos) {
            // The friendship, watched by the state-based check below.
            g.set_x_value(zenos, friend.0 + 1);
        }
        // "Until end of turn, creatures other than Zenos and the chosen
        // creature get -2/-2."
        let others: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| g.is_creature(o) && o != zenos && o != friend)
            .collect();
        for o in others {
            g.pump_until_eot(o, -2, -2);
        }
        mtg_core::rules::state_based_actions(g);
        Resolution::Done
    }
    fn battlefield_state_check(&self, g: &mut Game, self_obj: ObjId) -> bool {
        // "When the chosen creature leaves the battlefield, transform."
        let v = g.objects.x_value[self_obj.idx()];
        if v == 0 || g.on_battlefield(ObjId(v - 1)) {
            return false;
        }
        g.set_x_value(self_obj, 0);
        mtg_core::rules::transform(g, self_obj);
        true
    }
}

/// Shinryu, Transcendent Rival: an 8/8 flier. Its transform-time opponent
/// choice and Burning Chains ("when the chosen player loses, you win")
/// are both no-ops with exactly two players — the only opponent losing
/// already ends the game in your favor.
struct ShinryuTranscendentRival;

impl CardBehavior for ShinryuTranscendentRival {}

/// Serah Farron // Crystallized Serah: both faces discount your first
/// legendary creature spell each turn; the crystal also rallies the
/// legends, and Serah steps into it at combat with two peers on the field.
struct SerahFarron;

impl SerahFarron {
    fn discount(g: &Game, self_obj: ObjId, spell: ObjId) -> u8 {
        let card = g.card(spell);
        if card.types.has(TypeSet::CREATURE)
            && card.supertypes.has(mtg_core::card::SuperTypes::LEGENDARY)
            && g.players[g.controller(self_obj).idx()].legendary_casts_this_turn == 0
        {
            2
        } else {
            0
        }
    }
}

impl CardBehavior for SerahFarron {
    fn spell_cost_reduction(&self, g: &Game, self_obj: ObjId, spell: ObjId) -> u8 {
        Self::discount(g, self_obj, spell)
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::BeginCombat
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::BeginCombat
            || g
                .creatures_of(g.controller(source))
                .filter(|&o| {
                    o != source
                        && g.card(o).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY)
                })
                .count()
                >= 2
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::BeginCombat
            || !g.on_battlefield(source)
            || g.card(source).transforms_into.is_none()
        {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Decline, Pick::Index(1)] // "you may transform"
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if pick == Pick::Index(1) {
            let source = g.objects.ability_source[ctx.source.idx()];
            if g.on_battlefield(source) {
                mtg_core::rules::transform(g, source);
            }
        }
        Resolution::Done
    }
}

/// Crystallized Serah: the discount, plus +2/+2 for your legends.
struct CrystallizedSerah;

impl CardBehavior for CrystallizedSerah {
    fn spell_cost_reduction(&self, g: &Game, self_obj: ObjId, spell: ObjId) -> u8 {
        SerahFarron::discount(g, self_obj, spell)
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        if g.controller(other) == g.controller(self_obj)
            && g.is_creature(other)
            && g.card(other).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY)
        {
            (2, 2)
        } else {
            (0, 0)
        }
    }
}

/// Jecht, Reluctant Guardian // Braska's Final Aeon: a connect may send
/// Jecht through exile and back as the Final Aeon — a menacing Saga that
/// bleeds the opponent and finally demands two bodies.
struct JechtReluctantGuardian;

impl CardBehavior for JechtReluctantGuardian {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::CombatDamageToPlayer
    }
    fn trigger_fires(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        kind != TriggerKind::CombatDamageToPlayer || x == Some(source.0)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if !g.on_battlefield(source) {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Decline, Pick::Index(1)] // "you may exile it"
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if pick != Pick::Index(1) {
            return Resolution::Done;
        }
        let jecht = g.objects.ability_source[ctx.source.idx()];
        if !g.on_battlefield(jecht) {
            return Resolution::Done;
        }
        // Exile and return transformed: a fresh object — counters, damage
        // and attachments gone (the exile strip), then the back face enters.
        let owner = g.objects.owner[jecht.idx()];
        g.move_to_zone(jecht, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        g.move_to_zone(jecht, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner));
        g.set_controller(jecht, owner);
        mtg_core::rules::transform(g, jecht);
        g.add_flag(jecht, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(jecht, ts);
        mtg_core::rules::on_permanent_entered(g, jecht);
        Resolution::Done
    }
}

/// Braska's Final Aeon: the Saga side. I/II bleed a card out of the
/// opponent and refill your hand; III takes two of their creatures.
struct BraskasFinalAeon;

impl BraskasFinalAeon {
    /// Chapter III's second body waits at stage 11; the first at 12.
    const SAC_BASE: u16 = 10;
}

impl CardBehavior for BraskasFinalAeon {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Chapter {
            return Resolution::Done;
        }
        let opp = ctx.controller.opponent();
        match ctx.x {
            1 | 2 => {
                // "Jecht Beam — each opponent discards a card and you draw."
                if g.hand(opp).is_empty() {
                    mtg_core::rules::draw_card(g, ctx.controller);
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: opp, stage: 1 }
            }
            3 => {
                // "Ultimate Jecht Shot — each opponent sacrifices two
                // creatures of their choice."
                let n = g.creatures_of(opp).count().min(2) as u16;
                if n == 0 {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: opp, stage: Self::SAC_BASE + n }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let opp = g.controller(source).opponent();
        if stage == 1 {
            g.hand(opp).iter().copied().map(Pick::Object).collect()
        } else {
            g.creatures_of(opp).map(Pick::Object).collect()
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let opp = ctx.controller.opponent();
        if stage == 1 {
            if let Pick::Object(o) = pick {
                if g.zone_of(o) == ZoneKind::Hand {
                    let owner = g.objects.owner[o.idx()];
                    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                }
            }
            mtg_core::rules::draw_card(g, ctx.controller);
            return Resolution::Done;
        }
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                mtg_core::rules::sacrifice_permanent(g, o);
            }
        }
        let left = stage - Self::SAC_BASE - 1;
        if left > 0 && g.creatures_of(opp).next().is_some() {
            return Resolution::NeedsChoice { player: opp, stage: Self::SAC_BASE + left };
        }
        Resolution::Done
    }
}

// ------------------------------------------------------ Eikon dominants

/// A fight (CR 701.12): each creature deals damage equal to its power to
/// the other, through the replacement funnel, then state-based actions.
fn fight(g: &mut Game, a: ObjId, b: ObjId) {
    if !g.on_battlefield(a) || !g.on_battlefield(b) {
        return;
    }
    let pa = mtg_core::rules::derived_pt(g, a).0.max(0) as i32;
    let pb = mtg_core::rules::derived_pt(g, b).0.max(0) as i32;
    for (src, victim, amt) in [(a, b, pa), (b, a, pb)] {
        let (vo, _, amt) = mtg_core::rules::replace_damage(g, src, Some(victim), None, amt);
        if let Some(v) = vo {
            if g.on_battlefield(v) && amt > 0 {
                g.add_damage(v, amt as u16);
                mtg_core::rules::on_damage_dealt(g, v);
            }
        }
    }
    mtg_core::rules::state_based_actions(g);
}

/// The dominant's flip: exile, then return transformed (a fresh object —
/// the Saga back enters with its first lore counter).
fn dominant_flip(g: &mut Game, o: ObjId) {
    if !g.on_battlefield(o) {
        return;
    }
    let owner = g.objects.owner[o.idx()];
    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner));
    g.set_controller(o, owner);
    mtg_core::rules::transform(g, o);
    g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
    let ts = g.next_timestamp();
    g.set_obj_timestamp(o, ts);
    mtg_core::rules::on_permanent_entered(g, o);
}

/// The warden's return: exile, then back front face up (the exile strip
/// reverts the face per CR 712.4a).
fn warden_return(g: &mut Game, o: ObjId) {
    if !g.on_battlefield(o) {
        return;
    }
    let owner = g.objects.owner[o.idx()];
    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
    g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner));
    g.set_controller(o, owner);
    g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
    let ts = g.next_timestamp();
    g.set_obj_timestamp(o, ts);
    mtg_core::rules::on_permanent_entered(g, o);
}

/// Dion, Bahamut's Dominant: a Knight on entry, flying for the cavalry on
/// your turn, and a {4}{W}{W} priming ritual.
struct DionBahamutsDominant;

impl CardBehavior for DionBahamutsDominant {
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        // Dragonfire Dive — during your turn, Dion and other Knights you
        // control have flying.
        if g.active == g.controller(self_obj)
            && g.controller(other) == g.controller(self_obj)
            && (other == self_obj || has_subtype(g, other, "Knight"))
        {
            Keywords::FLYING
        } else {
            Keywords::EMPTY
        }
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind == TriggerKind::EntersBattlefield {
            apply_effect(
                g,
                ctx,
                &Effect::CreateToken { card_name: "Knight", count: 1, who: Scope::You },
            );
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{W}{W}").tap().sorcery()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 {
            dominant_flip(g, source);
        }
    }
}

/// Bahamut, Warden of Light: two chapters of Wings, then Gigaflare and
/// back to the man.
struct BahamutWardenOfLight;

impl CardBehavior for BahamutWardenOfLight {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Chapter && g.objects.x_value[source.idx()] == 3 {
            vec![TargetRequirement::new(TargetKind::Permanent)]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Chapter {
            return;
        }
        match ctx.x {
            1 | 2 => {
                let others: Vec<ObjId> = g
                    .creatures_of(ctx.controller)
                    .filter(|&o| o != source)
                    .collect();
                for o in others {
                    mtg_core::rules::put_plus_counters(g, o, 1);
                    g.grant_keywords_until_eot(o, Keywords::FLYING);
                }
            }
            3 => {
                if let Some(t) = ctx.target(0).object() {
                    if g.on_battlefield(t) {
                        mtg_core::rules::destroy_permanent(g, t);
                        mtg_core::rules::state_based_actions(g);
                    }
                }
                warden_return(g, source);
            }
            _ => {}
        }
    }
}

/// Jill, Shiva's Dominant: a bounce on arrival and a {3}{U}{U} ritual.
struct JillShivasDominant;

impl CardBehavior for JillShivasDominant {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::NonlandPermanent).optional()] // "up to one"
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        _g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::EntersBattlefield || t.object() != Some(source) // "other"
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) {
                let owner = g.objects.owner[t.idx()];
                g.move_to_zone(t, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
            }
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{3}{U}{U}").tap().sorcery()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 {
            dominant_flip(g, source);
        }
    }
}

/// Shiva, Warden of Ice: two chapters of Mesmerize, then Cold Snap and
/// back to Jill.
struct ShivaWardenOfIce;

impl CardBehavior for ShivaWardenOfIce {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Chapter && g.objects.x_value[source.idx()] <= 2 {
            vec![TargetRequirement::new(TargetKind::Creature)]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Chapter {
            return;
        }
        match ctx.x {
            1 | 2 => {
                if let Some(t) = ctx.target(0).object() {
                    if g.on_battlefield(t) {
                        g.grant_keywords_until_eot(t, Keywords::UNBLOCKABLE);
                    }
                }
            }
            3 => {
                let lands: Vec<ObjId> = g
                    .permanents_of(ctx.controller.opponent())
                    .filter(|&o| g.card(o).types.has(TypeSet::LAND))
                    .collect();
                for l in lands {
                    g.add_flag(l, mtg_core::state::ObjFlags::TAPPED);
                }
                warden_return(g, source);
            }
            _ => {}
        }
    }
}

/// Clive, Ifrit's Dominant: a hand refill scaled to red devotion, and the
/// {4}{R}{R} ritual that wakes the Eikon.
struct CliveIfritsDominant;

impl CliveIfritsDominant {
    fn devotion_to_red(g: &Game, p: PlayerId) -> u32 {
        g.permanents_of(p)
            .map(|o| g.card(o).mana_cost.colored[mtg_core::mana::Color::Red as usize] as u32)
            .sum()
    }
}

impl CardBehavior for CliveIfritsDominant {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let _ = g;
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Decline, Pick::Index(1)] // "you may discard your hand"
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if pick != Pick::Index(1) {
            return Resolution::Done;
        }
        let p = ctx.controller;
        let hand: Vec<ObjId> = g.hand(p).to_vec();
        for o in hand {
            let owner = g.objects.owner[o.idx()];
            g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
        }
        let n = Self::devotion_to_red(g, p);
        for _ in 0..n {
            mtg_core::rules::draw_card(g, p);
        }
        Resolution::Done
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{R}{R}").tap().sorcery()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 {
            dominant_flip(g, source);
        }
    }
}

/// Ifrit, Warden of Inferno: a lunge, then Brimstone rituals until the
/// third lore sends it home.
struct IfritWardenOfInferno;

impl CardBehavior for IfritWardenOfInferno {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Chapter && g.objects.x_value[source.idx()] == 1 {
            vec![TargetRequirement::new(TargetKind::Creature).optional()] // "up to one"
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        _g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::Chapter || t.object() != Some(source) // "other"
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Chapter {
            return;
        }
        match ctx.x {
            1 => {
                if let Some(t) = ctx.target(0).object() {
                    fight(g, source, t);
                }
            }
            2 | 3 => {
                // Brimstone — {R}{R}{R}{R} into the pool as the chapter
                // resolves.
                let p = ctx.controller;
                let mut pool = g.players[p.idx()].pool;
                pool.add(Color::Red, 4);
                g.set_pool(p, pool);
                if g.objects.x_value[source.idx()] >= 3 {
                    warden_return(g, source);
                }
            }
            _ => {}
        }
    }
}

/// Joshua, Phoenix's Dominant: loot up to two on entry, and a {3}{R}{W}
/// ritual.
struct JoshuaPhoenixsDominant;

impl CardBehavior for JoshuaPhoenixsDominant {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if g.hand(ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 1 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g.hand(p).iter().copied().map(Pick::Object).collect();
        picks.push(Pick::Decline); // "up to two"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        // Stage = picks made so far + 1; a decline stops and draws that many.
        let p = ctx.controller;
        match pick {
            Pick::Object(o) if g.zone_of(o) == ZoneKind::Hand => {
                let owner = g.objects.owner[o.idx()];
                g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                if stage == 1 && !g.hand(p).is_empty() {
                    return Resolution::NeedsChoice { player: p, stage: 2 };
                }
                for _ in 0..stage {
                    mtg_core::rules::draw_card(g, p);
                }
                Resolution::Done
            }
            _ => {
                for _ in 0..(stage - 1) {
                    mtg_core::rules::draw_card(g, p);
                }
                Resolution::Done
            }
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{3}{R}{W}").tap().sorcery()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 {
            dominant_flip(g, source);
        }
    }
}

/// Phoenix, Warden of Fire: two chapters of flames, then a mass rebirth
/// and back to Joshua.
struct PhoenixWardenOfFire;

impl PhoenixWardenOfFire {
    /// Chapter III's rebirth: resolution picks with a shrinking mana-value
    /// budget (stage = remaining + 1; "any number of targets with total
    /// mana value 6 or less" collapsed to sequential picks).
    const BUDGET: u16 = 6;
}

impl CardBehavior for PhoenixWardenOfFire {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if kind != TriggerKind::Chapter {
            return Resolution::Done;
        }
        match ctx.x {
            1 | 2 => {
                apply_effect(g, ctx, &Effect::DealDamage { amount: 2, to: Scope::Opponent });
                Resolution::Done
            }
            3 => {
                let any = g
                    .zone(ZoneKind::Graveyard, ctx.controller)
                    .iter()
                    .any(|&o| {
                        g.card(o).types.has(TypeSet::CREATURE)
                            && g.card(o).mana_cost.mana_value() <= Self::BUDGET as u8
                    });
                if !any {
                    warden_return(g, source);
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: Self::BUDGET + 1 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let budget = (stage - 1) as u8;
        let mut picks: Vec<Pick> = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .copied()
            .filter(|&o| {
                g.card(o).types.has(TypeSet::CREATURE)
                    && g.card(o).mana_cost.mana_value() <= budget
            })
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "any number" includes stopping
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let source = g.objects.ability_source[ctx.source.idx()];
        let budget = (stage - 1) as u8;
        match pick {
            Pick::Object(o)
                if g.zone_of(o) == ZoneKind::Graveyard
                    && g.card(o).mana_cost.mana_value() <= budget =>
            {
                let mv = g.card(o).mana_cost.mana_value();
                let owner = g.objects.owner[o.idx()];
                mtg_core::rules::leave_graveyard(
                    g,
                    o,
                    mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner),
                );
                g.set_controller(o, ctx.controller);
                g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
                let ts = g.next_timestamp();
                g.set_obj_timestamp(o, ts);
                mtg_core::rules::on_permanent_entered(g, o);
                let left = budget - mv;
                let more = g.zone(ZoneKind::Graveyard, ctx.controller).iter().any(|&c| {
                    g.card(c).types.has(TypeSet::CREATURE)
                        && g.card(c).mana_cost.mana_value() <= left
                });
                if more {
                    return Resolution::NeedsChoice {
                        player: ctx.controller,
                        stage: left as u16 + 1,
                    };
                }
                warden_return(g, source);
                Resolution::Done
            }
            _ => {
                warden_return(g, source);
                Resolution::Done
            }
        }
    }
}

// ---------------------------------------------------------- villain pairs

/// Kuja, Genome Sorcerer: a nightly Wizard, and at four the trance takes
/// hold.
struct KujaGenomeSorcerer;

impl CardBehavior for KujaGenomeSorcerer {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EndStep
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EndStep || g.active != ctx.controller || !g.on_battlefield(source)
        {
            return;
        }
        apply_effect(
            g,
            ctx,
            &Effect::CreateToken { card_name: "Wizard", count: 1, who: Scope::You },
        );
        let wizards = g
            .creatures_of(ctx.controller)
            .filter(|&o| has_subtype(g, o, "Wizard"))
            .count();
        if wizards >= 4 {
            mtg_core::rules::transform(g, source);
        }
    }
}

/// Trance Kuja, Fate Defied: Flare Star — your Wizards hit twice as hard.
struct TranceKujaFateDefied;

impl CardBehavior for TranceKujaFateDefied {
    fn doubles_damage_from(&self, g: &Game, self_obj: ObjId, source: ObjId) -> bool {
        g.on_battlefield(source)
            && g.controller(source) == g.controller(self_obj)
            && has_subtype(g, source, "Wizard")
    }
}

/// Kefka, Court Mage: a discard-and-profit court trick on entry and
/// attack, and an {8} coup that ruins everyone else's board on the way to
/// godhood.
struct KefkaCourtMage;

impl KefkaCourtMage {
    /// Stage 1: controller's discard. Stage 2: opponent's (the first
    /// discard's card types ride the trigger object's eot_toughness).
    /// Stage 3: the {8} sacrifice pick, by the opponent.
    const COUP: u16 = 3;
}

impl CardBehavior for KefkaCourtMage {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::Attacks)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let me = ctx.controller;
        if !g.hand(me).is_empty() {
            return Resolution::NeedsChoice { player: me, stage: 1 };
        }
        if !g.hand(me.opponent()).is_empty() {
            return Resolution::NeedsChoice { player: me.opponent(), stage: 2 };
        }
        Resolution::Done
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let me = g.objects.controller[source.idx()];
        match stage {
            1 => g.hand(me).iter().copied().map(Pick::Object).collect(),
            2 => g.hand(me.opponent()).iter().copied().map(Pick::Object).collect(),
            _ => g
                .permanents_of(me.opponent())
                .map(Pick::Object)
                .collect(),
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let me = ctx.controller;
        match stage {
            1 => {
                let mut types = TypeSet(0);
                if let Pick::Object(o) = pick {
                    if g.zone_of(o) == ZoneKind::Hand {
                        types = g.card(o).types;
                        let owner = g.objects.owner[o.idx()];
                        g.move_to_zone(
                            o,
                            mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner),
                        );
                    }
                }
                g.set_eot_toughness(ctx.source, types.0 as i16);
                if !g.hand(me.opponent()).is_empty() {
                    return Resolution::NeedsChoice { player: me.opponent(), stage: 2 };
                }
                let n = types.0.count_ones();
                for _ in 0..n {
                    mtg_core::rules::draw_card(g, me);
                }
                Resolution::Done
            }
            2 => {
                let mut types = TypeSet(g.objects.eot_toughness[ctx.source.idx()] as u16);
                if let Pick::Object(o) = pick {
                    if g.zone_of(o) == ZoneKind::Hand {
                        types = types.union(g.card(o).types);
                        let owner = g.objects.owner[o.idx()];
                        g.move_to_zone(
                            o,
                            mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner),
                        );
                    }
                }
                let n = types.0.count_ones();
                for _ in 0..n {
                    mtg_core::rules::draw_card(g, me);
                }
                Resolution::Done
            }
            _ => {
                // The coup: their sacrifice, then godhood.
                if let Pick::Object(o) = pick {
                    if g.on_battlefield(o) {
                        mtg_core::rules::sacrifice_permanent(g, o);
                    }
                }
                let kefka = g.objects.ability_source[ctx.source.idx()];
                if g.on_battlefield(kefka) {
                    mtg_core::rules::transform(g, kefka);
                }
                Resolution::Done
            }
        }
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{8}").sorcery()]
    }
    fn resolve_activated_staged(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        if index != 0 {
            return Resolution::Done;
        }
        let opp = ctx.controller.opponent();
        if g.permanents_of(opp).next().is_none() {
            if g.on_battlefield(source) {
                mtg_core::rules::transform(g, source);
            }
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: opp, stage: Self::COUP }
    }
}

/// Kefka, Ruler of Ruin: every drop of an opponent's blood on your turn
/// is a card.
struct KefkaRulerOfRuin;

impl CardBehavior for KefkaRulerOfRuin {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::OpponentLostLife
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        // "During your turn" — intervening if (CR 603.4).
        kind != TriggerKind::OpponentLostLife || g.active == g.controller(source)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::OpponentLostLife {
            return;
        }
        let me = g.objects.controller[source.idx()];
        if g.active != me {
            return;
        }
        for _ in 0..ctx.x {
            mtg_core::rules::draw_card(g, me);
        }
    }
}

/// Sephiroth, Fabled SOLDIER // One-Winged Angel: one struct, both faces.
/// The soldier feeds on deaths and, at the fourth toll of the bell in one
/// turn, ascends — leaving a Super Nova emblem behind.
struct SephirothFabledSoldier;

impl SephirothFabledSoldier {
    /// Per-turn resolution counter in x_value, turn-tagged so stale counts
    /// from earlier turns read as zero: (turn & 0xFF) << 8 | count.
    fn bump_toll(g: &mut Game, o: ObjId) -> u16 {
        let tag = (g.turn as u16 & 0xFF) << 8;
        let v = g.objects.x_value[o.idx()];
        let count = if v & 0xFF00 == tag { (v & 0xFF) + 1 } else { 1 };
        g.set_x_value(o, tag | count.min(0xFF));
        count
    }
}

impl CardBehavior for SephirothFabledSoldier {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(
            kind,
            TriggerKind::EntersBattlefield
                | TriggerKind::Attacks
                | TriggerKind::SomethingDied
                | TriggerKind::Reflexive
        )
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        x: Option<u16>,
    ) -> bool {
        match kind {
            // "Whenever ANOTHER creature dies" — front face only.
            TriggerKind::SomethingDied => {
                g.card(source).transforms_into.is_some()
                    && x.is_some_and(|id| {
                        let dead = ObjId(id);
                        dead != source && g.card(dead).types.has(TypeSet::CREATURE)
                    })
            }
            _ => true,
        }
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let me = ctx.controller;
        match kind {
            TriggerKind::EntersBattlefield | TriggerKind::Attacks => {
                // "You may sacrifice another creature. If you do, draw" —
                // the angel's attack version sacrifices any number instead.
                let winged = g.card(source).transforms_into.is_none();
                let any = g.creatures_of(me).any(|o| o != source);
                if !any {
                    return Resolution::Done;
                }
                let _ = winged;
                Resolution::NeedsChoice { player: me, stage: 1 }
            }
            TriggerKind::SomethingDied => {
                // "Target opponent loses 1 life and you gain 1 life." In two
                // players the target is forced; collapsed to resolution.
                mtg_core::rules::lose_life(g, me.opponent(), 1);
                mtg_core::rules::gain_life(g, me, 1);
                mtg_core::rules::state_based_actions(g);
                if g.on_battlefield(source) && g.card(source).transforms_into.is_some() {
                    let toll = Self::bump_toll(g, source);
                    if toll == 4 {
                        // Super Nova: the ascension mints the emblem.
                        mtg_core::rules::transform(g, source);
                        let angel = g.objects.card[source.idx()];
                        mtg_core::rules::arm_emblem(g, angel, me);
                    }
                }
                Resolution::Done
            }
            TriggerKind::Reflexive => {
                // The emblem: a creature died. Same drain as the soldier's.
                mtg_core::rules::lose_life(g, me.opponent(), 1);
                mtg_core::rules::gain_life(g, me, 1);
                mtg_core::rules::state_based_actions(g);
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let src = g.objects.ability_source[source.idx()];
        let anchor = if src.is_some() { src } else { source };
        let me = g.objects.controller[source.idx()];
        let mut picks: Vec<Pick> = g
            .creatures_of(me)
            .filter(|&o| o != anchor)
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "you may"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let me = ctx.controller;
        let seph = g.objects.ability_source[ctx.source.idx()];
        match pick {
            Pick::Object(o) if g.on_battlefield(o) => {
                mtg_core::rules::sacrifice_permanent(g, o);
                mtg_core::rules::draw_card(g, me);
                // The angel keeps feeding ("any number"); the soldier stops
                // at one.
                let winged =
                    g.on_battlefield(seph) && g.card(seph).transforms_into.is_none();
                if winged && g.creatures_of(me).any(|c| c != seph) {
                    return Resolution::NeedsChoice { player: me, stage: stage + 1 };
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
}

/// Garland, Knight of Cornelia // Chaos, the Endless: one struct, both
/// faces. Garland surveils on your noncreature spells and climbs out of
/// the grave as Chaos; Chaos's death is only ever a return to the deck.
struct GarlandKnightOfCornelia;

impl CardBehavior for GarlandKnightOfCornelia {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::CastNoncreature | TriggerKind::Dies)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        match kind {
            TriggerKind::CastNoncreature => {
                if g.library(ctx.controller).is_empty() || !g.on_battlefield(source) {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
            }
            TriggerKind::Dies => {
                // "When CHAOS dies, put it on the bottom of its owner's
                // library" — died-as stamp tells the faces apart.
                let died_as = g.objects.eot_toughness[ctx.source.idx()] as u16;
                let chaos = g.db.find_by_name("Chaos, the Endless");
                if Some(died_as) != chaos || g.zone_of(source) != ZoneKind::Graveyard {
                    return Resolution::Done;
                }
                let owner = g.objects.owner[source.idx()];
                g.move_to_zone_bottom(
                    source,
                    mtg_core::ids::ZoneKey::new(ZoneKind::Library, owner),
                );
                mtg_core::rules::on_left_graveyard(g, owner);
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        surveil1_options(g, g.controller(source))
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        surveil1_apply(g, ctx.controller, pick);
        Resolution::Done
    }
    fn graveyard_abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        // Only the front face climbs back out.
        if g.card(source).transforms_into.is_some() {
            vec![AbilitySpec::new("{3}{B}{B}{R}{R}").sorcery()]
        } else {
            Vec::new()
        }
    }
    fn resolve_graveyard_activated(
        &self,
        g: &mut Game,
        index: usize,
        source: ObjId,
        _ctx: &ResolveCtx,
    ) {
        if index != 0 || g.zone_of(source) != ZoneKind::Graveyard {
            return;
        }
        let owner = g.objects.owner[source.idx()];
        mtg_core::rules::leave_graveyard(
            g,
            source,
            mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner),
        );
        g.set_controller(source, owner);
        mtg_core::rules::transform(g, source);
        g.add_flag(source, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(source, ts);
        mtg_core::rules::on_permanent_entered(g, source);
    }
}

// ----------------------------------------------- Terra, limit breaks, seas

/// Terra, Magical Adept: an entry mill that fishes for enchantments, and
/// the Trance ritual.
struct TerraMagicalAdept;

impl CardBehavior for TerraMagicalAdept {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        _kind: TriggerKind,
        _source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let p = ctx.controller;
        let before = g.zone(ZoneKind::Graveyard, p).len();
        mtg_core::rules::mill_cards(g, p, 5);
        let milled = g.zone(ZoneKind::Graveyard, p).len() - before;
        let any_enchantment = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .rev()
            .take(milled)
            .any(|&o| g.card(o).types.has(TypeSet::ENCHANTMENT));
        if !any_enchantment {
            return Resolution::Done;
        }
        // The milled cards are the newest graveyard entries; the pick
        // stage re-derives them by count.
        Resolution::NeedsChoice { player: p, stage: milled as u16 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let p = g.objects.controller[source.idx()];
        let mut picks: Vec<Pick> = g
            .zone(ZoneKind::Graveyard, p)
            .iter()
            .rev()
            .take(stage as usize)
            .copied()
            .filter(|&o| g.card(o).types.has(TypeSet::ENCHANTMENT))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "up to one"
        picks
    }
    fn resume(&self, g: &mut Game, _ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.zone_of(o) == ZoneKind::Graveyard {
                let owner = g.objects.owner[o.idx()];
                mtg_core::rules::leave_graveyard(
                    g,
                    o,
                    mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner),
                );
            }
        }
        Resolution::Done
    }
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![AbilitySpec::new("{4}{R}{G}").tap().sorcery()]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, _ctx: &ResolveCtx) {
        if index == 0 {
            dominant_flip(g, source);
        }
    }
}

/// Esper Terra: three chapters of enchantment echoes, then a rainbow
/// burst and home.
struct EsperTerra;

impl CardBehavior for EsperTerra {
    fn saga_chapters(&self) -> u8 {
        4
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Chapter && g.objects.x_value[source.idx()] <= 3 {
            vec![TargetRequirement::new(TargetKind::Permanent).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        g: &Game,
        kind: TriggerKind,
        _source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        if kind != TriggerKind::Chapter {
            return true;
        }
        t.object().is_some_and(|o| {
            g.card(o).types.has(TypeSet::ENCHANTMENT)
                && !g.card(o).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY)
        })
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Chapter {
            return;
        }
        match ctx.x {
            1..=3 => {
                let Some(t) = ctx.target(0).object() else { return };
                if !g.on_battlefield(t) {
                    return;
                }
                let card = g.objects.card[t.idx()];
                let copy = mtg_core::rules::token_copy(g, card, ctx.controller, false);
                g.add_counter_keywords(copy, Keywords::HASTE);
                g.add_flag(copy, mtg_core::state::ObjFlags::SAC_AT_END_STEP);
                mtg_core::rules::on_permanent_entered(g, copy);
                // "If it's a Saga, put up to three lore counters on it" —
                // collapsed to all three, each queuing its crossed chapter.
                if g.card(copy).supertypes.has(mtg_core::card::SuperTypes::SAGA) {
                    for _ in 0..3 {
                        ClashOfTheEikons::add_lore(g, copy);
                    }
                }
            }
            4 => {
                let p = ctx.controller;
                let mut pool = g.players[p.idx()].pool;
                for c in mtg_core::mana::COLORS {
                    pool.add(c, 2);
                }
                g.set_pool(p, pool);
                warden_return(g, source);
            }
            _ => {}
        }
    }
}

/// Vincent's Limit Break: pick the beast — a chosen base body until end
/// of turn, and a death that is only a nap.
struct VincentsLimitBreak;

impl VincentsLimitBreak {
    const BODIES: [(u8, i16, i16); 3] = [(0, 3, 2), (1, 5, 2), (3, 7, 2)];
}

impl CardBehavior for VincentsLimitBreak {
    fn modes(&self, _g: &Game, _source: ObjId) -> u8 {
        3
    }
    fn mode_cost(&self, _g: &Game, _source: ObjId, mode: u8) -> Option<mtg_core::mana::ManaCost> {
        let mut c = mtg_core::mana::ManaCost::parse("{1}{B}").unwrap_or_default();
        c.generic = c.generic.saturating_add(Self::BODIES[mode as usize].0);
        Some(c)
    }
    fn mode_targets(&self, _g: &Game, _source: ObjId, _mode: u8) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature).yours()]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(t) = ctx.target(0).object() else { return };
        if !g.on_battlefield(t) {
            return;
        }
        let mode = g.spell_mode(ctx.source) as usize;
        let (_, bp, bt) = Self::BODIES[mode];
        // "Has the chosen base power and toughness" until end of turn:
        // pinned via the until-end-of-turn pump relative to the current
        // base — exact while nothing else sets its base this turn.
        let cur_p = g.objects.base_power[t.idx()];
        let cur_t = g.objects.base_toughness[t.idx()];
        let eot_p = g.objects.eot_power[t.idx()];
        let eot_t = g.objects.eot_toughness[t.idx()];
        g.pump_until_eot(t, bp - cur_p - eot_p, bt - cur_t - eot_t);
        // The granted dies-rider rides a floating death watcher, expiring
        // at cleanup with the rest of the grant.
        let card = g.objects.card[ctx.source.idx()];
        mtg_core::rules::arm_death_watcher(g, card, ctx.controller, t);
        mtg_core::rules::state_based_actions(g);
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Reflexive
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Reflexive {
            return;
        }
        // "When this creature dies, return it to the battlefield tapped."
        // The consumed watcher (ability_source) still holds the watched id.
        let watcher = g.objects.ability_source[ctx.source.idx()];
        let dead = ObjId(g.objects.x_value[watcher.idx()]);
        let _ = source;
        if g.zone_of(dead) != ZoneKind::Graveyard {
            return;
        }
        let owner = g.objects.owner[dead.idx()];
        mtg_core::rules::leave_graveyard(
            g,
            dead,
            mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner),
        );
        g.set_controller(dead, owner);
        g.add_flag(dead, mtg_core::state::ObjFlags::TAPPED);
        g.add_flag(dead, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(dead, ts);
        mtg_core::rules::on_permanent_entered(g, dead);
    }
}

/// Summon: Leviathan: the tide goes out on everyone who doesn't belong to
/// the sea, and while the song lasts, the sea's attacks draw cards.
struct SummonLeviathan;

impl SummonLeviathan {
    fn of_the_sea(g: &Game, o: ObjId) -> bool {
        ["Kraken", "Leviathan", "Merfolk", "Octopus", "Serpent"]
            .iter()
            .any(|t| has_subtype(g, o, t))
    }
}

impl CardBehavior for SummonLeviathan {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::Chapter | TriggerKind::Attacks)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::Chapter => match ctx.x {
                1 => {
                    let landlubbers: Vec<ObjId> = g
                        .battlefield()
                        .iter()
                        .copied()
                        .filter(|&o| g.is_creature(o) && !Self::of_the_sea(g, o))
                        .collect();
                    for o in landlubbers {
                        let owner = g.objects.owner[o.idx()];
                        g.move_to_zone(o, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner));
                    }
                }
                2 | 3 => {
                    // Arm the song until end of turn.
                    if g.on_battlefield(source) {
                        g.grant_keywords_until_eot(source, Keywords::TRIBE_ATTACK_DRAW);
                    }
                }
                _ => {}
            },
            TriggerKind::Attacks => {
                // Leviathan's own attack under the song also draws.
                if mtg_core::rules::derived_keywords(g, source).has(Keywords::TRIBE_ATTACK_DRAW)
                    && Self::of_the_sea(g, source)
                {
                    mtg_core::rules::draw_card(g, ctx.controller);
                }
            }
            _ => {}
        }
    }
    fn attacks_watcher(&self, g: &Game, self_obj: ObjId, attacker: ObjId) -> bool {
        // "Whenever a <sea tribe> creature attacks" while the song lasts —
        // other attackers route through the third-party watcher.
        attacker != self_obj
            && mtg_core::rules::derived_keywords(g, self_obj).has(Keywords::TRIBE_ATTACK_DRAW)
            && g.controller(attacker) == g.controller(self_obj)
            && Self::of_the_sea(g, attacker)
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        // Third-party attack watches arrive as Attacks triggers with the
        // attacker in the payload; the default path calls resolve_trigger.
        if kind == TriggerKind::Attacks && ctx.x != 0 && ObjId(ctx.x as u16) != source {
            if mtg_core::rules::derived_keywords(g, source).has(Keywords::TRIBE_ATTACK_DRAW) {
                mtg_core::rules::draw_card(g, ctx.controller);
            }
            return Resolution::Done;
        }
        self.resolve_trigger(g, kind, source, ctx);
        Resolution::Done
    }
}

// ------------------------------------------- Emperor, Venat, Ultimecia

/// The Emperor of Palamecia // The Lord Master of Hell: restricted mana
/// for spellcraft, counters for big spells, hell at three.
struct TheEmperorOfPalamecia;

impl CardBehavior for TheEmperorOfPalamecia {
    fn has_restricted_mana(&self) -> bool {
        true
    }
    fn restricted_mana(
        &self,
        g: &Game,
        self_obj: ObjId,
        purpose: SpendPurpose,
    ) -> Option<mtg_core::mana::ManaOption> {
        // Only the front face has the mana ability.
        if g.card(self_obj).transforms_into.is_none() {
            return None;
        }
        let ok = match purpose {
            SpendPurpose::Cast(card) => !g.card(card).types.has(TypeSet::CREATURE),
            SpendPurpose::Ability { .. } => false,
        };
        ok.then_some(mtg_core::mana::ManaOption {
            source: self_obj,
            produces: mtg_core::mana::ColorSet::of(Color::Blue)
                .union(mtg_core::mana::ColorSet::of(Color::Red)),
            amount: 1,
            colorless: false,
        })
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::CastNoncreature | TriggerKind::Attacks)
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::CastNoncreature => {
                // Front face: "if at least four mana was spent to cast it."
                if g.card(source).transforms_into.is_none()
                    || ctx.x < 4
                    || !g.on_battlefield(source)
                {
                    return;
                }
                mtg_core::rules::put_plus_counters(g, source, 1);
                if g.objects.plus_counters[source.idx()] >= 3 {
                    mtg_core::rules::transform(g, source);
                }
            }
            TriggerKind::Attacks => {
                // Back face: Starfall.
                if g.card(source).transforms_into.is_some() {
                    return;
                }
                let me = ctx.controller;
                let x = g
                    .zone(ZoneKind::Graveyard, me)
                    .iter()
                    .filter(|&&o| {
                        let ty = g.card(o).types;
                        !ty.has(TypeSet::CREATURE) && !ty.has(TypeSet::LAND)
                    })
                    .count() as i32;
                if x > 0 {
                    let (_, vp, amt) =
                        mtg_core::rules::replace_damage(g, source, None, Some(me.opponent()), x);
                    if let Some(p) = vp {
                        mtg_core::rules::lose_life(g, p, amt);
                    }
                    mtg_core::rules::state_based_actions(g);
                }
            }
            _ => {}
        }
    }
}

/// Venat, Heart of Hydaelyn // Hydaelyn, the Mothercrystal: a legendary
/// scholar's cantrip, a Sundering, and the crystal's combat blessings.
struct VenatHeartOfHydaelyn;

impl VenatHeartOfHydaelyn {
    /// Hydaelyn's blessing in x_value: bits 0..11 the blessed object id+1,
    /// bits 12..15 the grant turn (mod 16). "Until your next turn" is two
    /// turns of validity in a two-player game.
    fn blessing(g: &Game, o: ObjId) -> Option<ObjId> {
        let v = g.objects.x_value[o.idx()];
        if v & 0xFFF == 0 {
            return None;
        }
        let grant_turn = (v >> 12) & 0xF;
        let diff = (g.turn as u16).wrapping_sub(grant_turn) & 0xF;
        (diff <= 1).then(|| ObjId((v & 0xFFF) - 1))
    }
}

impl CardBehavior for VenatHeartOfHydaelyn {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::YouCastLegendary | TriggerKind::BeginCombat)
    }
    fn once_per_turn_trigger(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::YouCastLegendary
    }
    fn trigger_fires(
        &self,
        g: &Game,
        kind: TriggerKind,
        _instance: u8,
        source: ObjId,
        _x: Option<u16>,
    ) -> bool {
        match kind {
            // The cantrip is the front face's; the blessing the back's.
            TriggerKind::YouCastLegendary => g.card(source).transforms_into.is_some(),
            TriggerKind::BeginCombat => g.card(source).transforms_into.is_none(),
            _ => true,
        }
    }
    fn trigger_targets(&self, g: &Game, kind: TriggerKind, source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::BeginCombat && g.card(source).transforms_into.is_none() {
            vec![TargetRequirement::new(TargetKind::Creature).yours()]
        } else {
            Vec::new()
        }
    }
    fn trigger_target_legal(
        &self,
        _g: &Game,
        kind: TriggerKind,
        source: ObjId,
        _idx: usize,
        t: Target,
    ) -> bool {
        kind != TriggerKind::BeginCombat || t.object() != Some(source) // "another"
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::YouCastLegendary => {
                mtg_core::rules::draw_card(g, ctx.controller);
            }
            TriggerKind::BeginCombat => {
                let Some(t) = ctx.target(0).object() else { return };
                if !g.on_battlefield(t) || !g.on_battlefield(source) {
                    return;
                }
                mtg_core::rules::put_plus_counters(g, t, 1);
                // The blessing: indestructible until your next turn, held as
                // a static grant keyed on this object's x_value.
                let v = ((g.turn as u16 & 0xF) << 12) | ((t.0 + 1) & 0xFFF);
                g.set_x_value(source, v);
                if g.card(t).supertypes.has(mtg_core::card::SuperTypes::LEGENDARY) {
                    mtg_core::rules::draw_card(g, ctx.controller);
                }
            }
            _ => {}
        }
    }
    fn static_keyword_grant(&self, g: &Game, self_obj: ObjId, other: ObjId) -> Keywords {
        // Back face only; the blessing dies with the crystal (a documented
        // collapse — the printed grant would survive her leaving).
        if g.card(self_obj).transforms_into.is_none()
            && Self::blessing(g, self_obj) == Some(other)
        {
            Keywords::INDESTRUCTIBLE
        } else {
            Keywords::EMPTY
        }
    }
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        if g.card(source).transforms_into.is_none() {
            return Vec::new(); // the crystal has no Sundering
        }
        vec![AbilitySpec::new("{7}")
            .tap()
            .sorcery()
            .target(TargetRequirement::new(TargetKind::NonlandPermanent))]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        if index != 0 {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) {
                let owner = g.objects.owner[t.idx()];
                g.move_to_zone(t, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
            }
        }
        if g.on_battlefield(source) {
            mtg_core::rules::transform(g, source);
        }
    }
}

/// Ultimecia, Time Sorceress // Ultimecia, Omnipotent: surveil engine,
/// and an end-step ritual that compresses time itself.
struct UltimeciaTimeSorceress;

impl UltimeciaTimeSorceress {
    const SURV_A: u16 = 2;
    const SURV_B_KEPT: u16 = 3;
    const SURV_B_MILLED: u16 = 4;
    const SURV_ORDER: u16 = 5;
    /// Ritual stages: 1 = the pay choice; 10+n = exile n more cards.
    const EXILE_BASE: u16 = 10;

    fn ritual_cost() -> mtg_core::mana::ManaCost {
        mtg_core::mana::ManaCost::parse("{4}{U}{U}{B}{B}").unwrap_or_default()
    }
}

impl CardBehavior for UltimeciaTimeSorceress {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(
            kind,
            TriggerKind::EntersBattlefield | TriggerKind::Attacks | TriggerKind::EndStep
        )
    }
    fn resolve_trigger_staged(
        &self,
        g: &mut Game,
        kind: TriggerKind,
        source: ObjId,
        ctx: &ResolveCtx,
    ) -> Resolution {
        let me = ctx.controller;
        match kind {
            TriggerKind::EntersBattlefield | TriggerKind::Attacks => {
                if g.library(me).is_empty() {
                    return Resolution::Done;
                }
                mtg_core::rules::on_scry_or_surveil(g, me);
                Resolution::NeedsChoice { player: me, stage: Self::SURV_A }
            }
            TriggerKind::EndStep => {
                // Front face, your end step, eight in the yard, mana in
                // reach: the ritual is on offer.
                if g.active != me
                    || !g.on_battlefield(source)
                    || g.card(source).transforms_into.is_none()
                    || g.zone(ZoneKind::Graveyard, me).len() < 8
                {
                    return Resolution::Done;
                }
                let options = mtg_core::movegen::mana_options(g, me);
                let pool = g.players[me.idx()].pool;
                if !mtg_core::mana::ManaSolver::can_pay(&options, &Self::ritual_cost(), &pool) {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: me, stage: 1 }
            }
            _ => Resolution::Done,
        }
    }
    fn choice_options(&self, g: &Game, source: ObjId, stage: u16) -> Vec<Pick> {
        let me = g.objects.controller[source.idx()];
        match stage {
            1 => {
                let options = mtg_core::movegen::mana_options(g, me);
                let n =
                    mtg_core::mana::ManaSolver::payments(&options, &Self::ritual_cost(), 8).len();
                let mut picks = vec![Pick::Decline];
                picks.extend((1..=n).map(|i| Pick::Index(i as u8)));
                picks
            }
            s if s >= Self::EXILE_BASE => g
                .zone(ZoneKind::Graveyard, me)
                .iter()
                .copied()
                .map(Pick::Object)
                .collect(),
            Self::SURV_A | Self::SURV_B_MILLED | Self::SURV_B_KEPT | Self::SURV_ORDER => {
                vec![Pick::Index(0), Pick::Index(1)]
            }
            _ => vec![Pick::Decline],
        }
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let me = ctx.controller;
        match stage {
            1 => {
                let Pick::Index(i) = pick else { return Resolution::Done };
                if i == 0 {
                    return Resolution::Done;
                }
                let options = mtg_core::movegen::mana_options(g, me);
                let payments =
                    mtg_core::mana::ManaSolver::payments(&options, &Self::ritual_cost(), 8);
                let Some(payment) = payments.get(i as usize - 1) else {
                    return Resolution::Done;
                };
                let mut pool = g.players[me.idx()].pool;
                mtg_core::movegen::pay_taps(g, payment, &mut pool);
                let paid = pool.try_spend(&Self::ritual_cost());
                debug_assert!(paid, "offered an unpayable ritual");
                g.set_pool(g.objects.controller[ctx.source.idx()], pool);
                Resolution::NeedsChoice { player: me, stage: Self::EXILE_BASE + 8 }
            }
            s if s >= Self::EXILE_BASE => {
                if let Pick::Object(o) = pick {
                    if g.zone_of(o) == ZoneKind::Graveyard {
                        let owner = g.objects.owner[o.idx()];
                        mtg_core::rules::leave_graveyard(
                            g,
                            o,
                            mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner),
                        );
                    }
                }
                let left = s - Self::EXILE_BASE - 1;
                if left > 0 && !g.zone(ZoneKind::Graveyard, me).is_empty() {
                    return Resolution::NeedsChoice { player: me, stage: Self::EXILE_BASE + left };
                }
                // Time Compression: godhood, and an extra turn after this
                // one (the transform trigger collapsed to the same moment).
                let ult = g.objects.ability_source[ctx.source.idx()];
                if g.on_battlefield(ult) {
                    mtg_core::rules::transform(g, ult);
                    let n = g.extra_turns;
                    g.set_extra_turns(n + 1);
                }
                Resolution::Done
            }
            // The surveil-2 machine, shared shape with Namazu Trader.
            Self::SURV_A => {
                let yard = pick == Pick::Index(1);
                let had_second = g.library(me).len() >= 2;
                if yard {
                    mtg_core::rules::mill_card(g, me);
                }
                if !had_second {
                    return Resolution::Done;
                }
                Resolution::NeedsChoice {
                    player: me,
                    stage: if yard { Self::SURV_B_MILLED } else { Self::SURV_B_KEPT },
                }
            }
            Self::SURV_B_MILLED => {
                if pick == Pick::Index(1) {
                    mtg_core::rules::mill_card(g, me);
                }
                Resolution::Done
            }
            Self::SURV_B_KEPT => {
                let n = g.library(me).len();
                let b = g.library(me)[n - 2];
                if pick == Pick::Index(1) {
                    let owner = g.objects.owner[b.idx()];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                    return Resolution::Done;
                }
                Resolution::NeedsChoice { player: me, stage: Self::SURV_ORDER }
            }
            Self::SURV_ORDER => {
                if pick == Pick::Index(1) {
                    let n = g.library(me).len();
                    let b = g.library(me)[n - 2];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(ZoneKind::Library, me));
                }
                Resolution::Done
            }
            _ => Resolution::Done,
        }
    }
}

// -------------------------------------------------------- adventure faces

/// Mage Siege (Lindblum's Adventure): a pinging Wizard on retainer.
struct MageSiege;

impl CardBehavior for MageSiege {
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        apply_effect(
            g,
            ctx,
            &Effect::CreateToken { card_name: "Wizard", count: 1, who: Scope::You },
        );
    }
}

/// Reactor Raid (Midgar's Adventure): feed the reactor, skim two cards.
struct ReactorRaid;

impl CardBehavior for ReactorRaid {
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let any = g
            .permanents_of(ctx.controller)
            .any(|o| g.card(o).types.has(TypeSet::ARTIFACT) || g.is_creature(o));
        if !any {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let p = g.controller(source);
        let mut picks: Vec<Pick> = g
            .permanents_of(p)
            .filter(|&o| g.card(o).types.has(TypeSet::ARTIFACT) || g.is_creature(o))
            .map(Pick::Object)
            .collect();
        picks.push(Pick::Decline); // "you may"
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(o) = pick {
            if g.on_battlefield(o) {
                mtg_core::rules::sacrifice_permanent(g, o);
                mtg_core::rules::draw_card(g, ctx.controller);
                mtg_core::rules::draw_card(g, ctx.controller);
            }
        }
        Resolution::Done
    }
}

/// Faith & Grief (Ishgard's Adventure): two relics back from the grave.
struct FaithAndGrief;

fn artifact_or_enchantment_card(g: &Game, o: ObjId) -> bool {
    let ty = g.card(o).types;
    ty.has(TypeSet::ARTIFACT) || ty.has(TypeSet::ENCHANTMENT)
}

impl CardBehavior for FaithAndGrief {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![
            TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional(),
            TargetRequirement::new(TargetKind::CardInGraveyard).yours().optional(),
        ]
    }
    fn target_legal(&self, g: &Game, _source: ObjId, _idx: usize, t: Target) -> bool {
        t.object().is_none_or(|o| artifact_or_enchantment_card(g, o))
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        for t in &ctx.targets {
            if let Some(o) = t.object() {
                if g.zone_of(o) == ZoneKind::Graveyard {
                    let owner = g.objects.owner[o.idx()];
                    mtg_core::rules::leave_graveyard(
                        g,
                        o,
                        mtg_core::ids::ZoneKey::new(ZoneKind::Hand, owner),
                    );
                }
            }
        }
    }
}

/// Lasting Fayth (Zanarkand's Adventure): a Hero sized to your lands.
struct LastingFayth;

impl CardBehavior for LastingFayth {
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(card) = g.db.find_by_name("Hero") else { return };
        let hero = mtg_core::rules::token_copy(g, card, ctx.controller, false);
        mtg_core::rules::on_permanent_entered(g, hero);
        let lands = g
            .permanents_of(ctx.controller)
            .filter(|&o| g.card(o).types.has(TypeSet::LAND))
            .count() as i16;
        if lands > 0 && g.on_battlefield(hero) {
            mtg_core::rules::put_plus_counters(g, hero, lands);
        }
    }
}

/// Overture (Jidoor's Adventure): half their library into the yard.
struct Overture;

impl CardBehavior for Overture {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Player).opponent()]
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Target::Player(p) = ctx.target(0) else { return };
        let half = (g.library(p).len() / 2) as u32;
        mtg_core::rules::mill_cards(g, p, half);
    }
}

// --------------------------------------- Esper Origins, Alexander, Ultima

/// Esper Origins: surveil and a sip of life — and from the graveyard, the
/// Esper itself climbs onto the battlefield.
struct EsperOrigins;

impl EsperOrigins {
    const SURV_A: u16 = 1;
    const SURV_B_KEPT: u16 = 2;
    const SURV_B_MILLED: u16 = 3;
    const SURV_ORDER: u16 = 4;
}

impl CardBehavior for EsperOrigins {
    fn flashback_cost(&self, _g: &Game, _spell: ObjId) -> Option<mtg_core::mana::ManaCost> {
        mtg_core::mana::ManaCost::parse("{3}{G}")
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let p = ctx.controller;
        mtg_core::rules::gain_life(g, p, 2);
        if g.library(p).is_empty() {
            return self.finish(g, ctx);
        }
        mtg_core::rules::on_scry_or_surveil(g, p);
        Resolution::NeedsChoice { player: p, stage: Self::SURV_A }
    }
    fn choice_options(&self, _g: &Game, _source: ObjId, _stage: u16) -> Vec<Pick> {
        vec![Pick::Index(0), Pick::Index(1)]
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, stage: u16, pick: Pick) -> Resolution {
        let p = ctx.controller;
        match stage {
            Self::SURV_A => {
                let yard = pick == Pick::Index(1);
                let had_second = g.library(p).len() >= 2;
                if yard {
                    mtg_core::rules::mill_card(g, p);
                }
                if !had_second {
                    return self.finish(g, ctx);
                }
                Resolution::NeedsChoice {
                    player: p,
                    stage: if yard { Self::SURV_B_MILLED } else { Self::SURV_B_KEPT },
                }
            }
            Self::SURV_B_MILLED => {
                if pick == Pick::Index(1) {
                    mtg_core::rules::mill_card(g, p);
                }
                self.finish(g, ctx)
            }
            Self::SURV_B_KEPT => {
                let n = g.library(p).len();
                let b = g.library(p)[n - 2];
                if pick == Pick::Index(1) {
                    let owner = g.objects.owner[b.idx()];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(ZoneKind::Graveyard, owner));
                    return self.finish(g, ctx);
                }
                Resolution::NeedsChoice { player: p, stage: Self::SURV_ORDER }
            }
            Self::SURV_ORDER => {
                if pick == Pick::Index(1) {
                    let n = g.library(p).len();
                    let b = g.library(p)[n - 2];
                    g.move_to_zone(b, mtg_core::ids::ZoneKey::new(ZoneKind::Library, p));
                }
                self.finish(g, ctx)
            }
            _ => Resolution::Done,
        }
    }
}

impl EsperOrigins {
    /// "If this spell was cast from a graveyard, exile it, then put it
    /// onto the battlefield transformed ... with a finality counter."
    fn finish(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let spell = ctx.source;
        if !g.has_flag(spell, mtg_core::state::ObjFlags::FLASHBACK)
            || g.zone_of(spell) != ZoneKind::Stack
        {
            return Resolution::Done; // a hand cast: to the graveyard as usual
        }
        let owner = g.objects.owner[spell.idx()];
        g.clear_flag(spell, mtg_core::state::ObjFlags::FLASHBACK);
        g.set_ability_kind(spell, 0);
        g.set_x_value(spell, 0);
        g.move_to_zone(spell, mtg_core::ids::ZoneKey::new(ZoneKind::Exile, owner));
        g.move_to_zone(spell, mtg_core::ids::ZoneKey::new(ZoneKind::Battlefield, owner));
        g.set_controller(spell, owner);
        mtg_core::rules::transform(g, spell);
        g.add_counter_keywords(spell, Keywords::EXILES_WHEN_DYING); // finality
        g.add_flag(spell, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let ts = g.next_timestamp();
        g.set_obj_timestamp(spell, ts);
        mtg_core::rules::on_permanent_entered(g, spell);
        Resolution::Done
    }
}

/// Summon: Esper Maduin: a reveal, a burst of green, and a rally.
struct SummonEsperMaduin;

impl CardBehavior for SummonEsperMaduin {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Chapter {
            return;
        }
        let p = ctx.controller;
        match ctx.x {
            1 => {
                // "Reveal the top card of your library. If it's a permanent
                // card, put it into your hand."
                if let Some(&top) = g.library(p).last() {
                    if g.card(top).types.is_permanent() {
                        g.move_to_zone(top, mtg_core::ids::ZoneKey::new(ZoneKind::Hand, p));
                    }
                }
            }
            2 => {
                let mut pool = g.players[p.idx()].pool;
                pool.add(Color::Green, 2);
                g.set_pool(p, pool);
            }
            3 => {
                let others: Vec<ObjId> =
                    g.creatures_of(p).filter(|&o| o != source).collect();
                for o in others {
                    g.pump_until_eot(o, 2, 2);
                    g.grant_keywords_until_eot(o, Keywords::TRAMPLE);
                }
            }
            _ => {}
        }
    }
}

/// Crystal Fragments: a modest blade with a {5}{W}{W} awakening.
struct CrystalFragments;

impl CrystalFragments {
    fn inner() -> Equipment {
        Equipment::plain("{1}", (1, 1))
    }
}

impl CardBehavior for CrystalFragments {
    fn abilities(&self, g: &Game, source: ObjId) -> Vec<AbilitySpec> {
        let mut specs = Self::inner().abilities(g, source);
        specs.push(AbilitySpec::new("{5}{W}{W}").sorcery());
        specs
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, source: ObjId, ctx: &ResolveCtx) {
        match index {
            0 => Self::inner().resolve_activated(g, index, source, ctx),
            1 => dominant_flip(g, source),
            _ => {}
        }
    }
    fn static_pt_bonus(&self, g: &Game, self_obj: ObjId, other: ObjId) -> (i16, i16) {
        Self::inner().static_pt_bonus(g, self_obj, other)
    }
}

/// Summon: Alexander: two chapters of sanctuary, then judgment.
struct SummonAlexander;

impl CardBehavior for SummonAlexander {
    fn saga_chapters(&self) -> u8 {
        3
    }
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Chapter
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Chapter {
            return;
        }
        match ctx.x {
            1 | 2 => {
                // "Prevent all damage that would be dealt to creatures you
                // control this turn."
                g.set_creature_damage_shield(ctx.controller, true);
            }
            3 => {
                let theirs: Vec<ObjId> =
                    g.creatures_of(ctx.controller.opponent()).collect();
                for o in theirs {
                    g.add_flag(o, mtg_core::state::ObjFlags::TAPPED);
                }
            }
            _ => {}
        }
    }
}

/// Ultima, Origin of Oblivion: blight spreads with every attack, and every
/// colorless land tap echoes.
struct UltimaOriginOfOblivion;

impl CardBehavior for UltimaOriginOfOblivion {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::Attacks
    }
    fn trigger_targets(&self, _g: &Game, kind: TriggerKind, _source: ObjId) -> Vec<TargetRequirement> {
        if kind == TriggerKind::Attacks {
            vec![TargetRequirement::new(TargetKind::Land)]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::Attacks {
            return;
        }
        if let Some(t) = ctx.target(0).object() {
            if g.on_battlefield(t) {
                // The blight counter: a persistent counter-keyword marker.
                // The engine strips land types (subtype queries), locks the
                // native mana ability, and leaves "{T}: Add {C}" for as
                // long as the marker lasts.
                g.add_counter_keywords(t, Keywords::BLIGHT);
            }
        }
    }
    fn extra_colorless_on_land_tap(&self, g: &Game, self_obj: ObjId) -> u8 {
        let _ = g;
        let _ = self_obj;
        1
    }
}

// ------------------------------------------------- control changes and coins

/// Zidane, Tantalus Thief: ETB threatens an opponent's creature (untap,
/// lifelink + haste, back at cleanup), and every time an opponent takes a
/// permanent *from* you — including taking back what Zidane borrowed when
/// the until-end-of-turn effect expires — you pocket a Treasure.
struct ZidaneTantalusThief;

impl CardBehavior for ZidaneTantalusThief {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        matches!(kind, TriggerKind::EntersBattlefield | TriggerKind::LosesControl)
    }
    fn trigger_targets(
        &self,
        _g: &Game,
        kind: TriggerKind,
        _source: ObjId,
    ) -> Vec<TargetRequirement> {
        if kind == TriggerKind::EntersBattlefield {
            vec![TargetRequirement::new(TargetKind::Creature).opponent()]
        } else {
            Vec::new()
        }
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        match kind {
            TriggerKind::EntersBattlefield => {
                if let Some(t) = ctx.target(0).object() {
                    if g.on_battlefield(t) {
                        mtg_core::rules::gain_control(g, t, ctx.controller, true);
                        mtg_core::rules::untap(g, t);
                        g.grant_keywords_until_eot(t, Keywords::LIFELINK.union(Keywords::HASTE));
                    }
                }
            }
            TriggerKind::LosesControl => {
                apply_effect(
                    g,
                    ctx,
                    &Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You },
                );
            }
            _ => {}
        }
    }
}

/// Unexpected Request: threaten target creature; optionally strap one of
/// your Equipment onto it, taking the Equipment back at the next end step.
struct UnexpectedRequest;

fn equipment_of(g: &Game, p: PlayerId) -> Vec<ObjId> {
    g.permanents_of(p).filter(|&o| has_subtype(g, o, "Equipment")).collect()
}

impl CardBehavior for UnexpectedRequest {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![TargetRequirement::new(TargetKind::Creature)]
    }
    fn resolve_staged(&self, g: &mut Game, ctx: &ResolveCtx) -> Resolution {
        let Some(t) = ctx.target(0).object() else {
            return Resolution::Done;
        };
        if !g.on_battlefield(t) {
            return Resolution::Done;
        }
        mtg_core::rules::gain_control(g, t, ctx.controller, true);
        mtg_core::rules::untap(g, t);
        g.grant_keywords_until_eot(t, Keywords::HASTE);
        if equipment_of(g, ctx.controller).is_empty() {
            return Resolution::Done;
        }
        Resolution::NeedsChoice { player: ctx.controller, stage: 0 }
    }
    fn choice_options(&self, g: &Game, source: ObjId, _stage: u16) -> Vec<Pick> {
        let mut picks: Vec<Pick> =
            equipment_of(g, g.controller(source)).into_iter().map(Pick::Object).collect();
        picks.push(Pick::Decline);
        picks
    }
    fn resume(&self, g: &mut Game, ctx: &ResolveCtx, _stage: u16, pick: Pick) -> Resolution {
        if let Pick::Object(e) = pick {
            if let Some(t) = ctx.target(0).object() {
                if g.on_battlefield(t) && g.on_battlefield(e) {
                    g.set_attached_to(e, t);
                    // "If you do, unattach it at the beginning of the next
                    // end step" — a delayed one-shot (CR 603.7).
                    g.add_flag(e, mtg_core::state::ObjFlags::UNATTACH_AT_END_STEP);
                }
            }
        }
        Resolution::Done
    }
}

/// Stolen Uniform: borrow any Equipment for the turn and strap it onto one
/// of your creatures; the armed rider slides it off if you lose the
/// Equipment again this turn while it sits on your creature.
struct StolenUniform;

impl CardBehavior for StolenUniform {
    fn targets(&self, _g: &Game, _source: ObjId) -> Vec<TargetRequirement> {
        vec![
            TargetRequirement::new(TargetKind::Creature).yours(),
            TargetRequirement::new(TargetKind::Artifact),
        ]
    }
    fn target_legal(&self, g: &Game, _source: ObjId, idx: usize, t: Target) -> bool {
        match (idx, t) {
            (1, Target::Object(o)) => has_subtype(g, o, "Equipment"),
            _ => true,
        }
    }
    fn resolve(&self, g: &mut Game, ctx: &ResolveCtx) {
        let Some(e) = ctx.target(1).object() else {
            return;
        };
        if !g.on_battlefield(e) {
            return;
        }
        mtg_core::rules::gain_control(g, e, ctx.controller, true);
        // Arm "when you lose control of that Equipment this turn" before
        // anything else can move it.
        let m = g.objects.turn_marks[e.idx()];
        g.set_turn_marks(e, m | mtg_core::rules::MARK_UNATTACH_ON_LOSS);
        // A partially-fizzled resolution still does what it can (CR 608.2c):
        // the Equipment is stolen even if the chosen creature is gone.
        if let Some(c) = ctx.target(0).object() {
            if g.on_battlefield(c) && g.is_creature(c) {
                g.set_attached_to(e, c);
            }
        }
    }
}

/// Edgar, King of Figaro: ETB draws per artifact; Two-Headed Coin rigs his
/// controller's first coin-flip event each turn.
struct EdgarKingOfFigaro;

impl CardBehavior for EdgarKingOfFigaro {
    fn triggers_on(&self, kind: TriggerKind) -> bool {
        kind == TriggerKind::EntersBattlefield
    }
    fn resolve_trigger(&self, g: &mut Game, kind: TriggerKind, _source: ObjId, ctx: &ResolveCtx) {
        if kind != TriggerKind::EntersBattlefield {
            return;
        }
        let n = count_of(g, ctx.controller, |g, o| g.card(o).types.has(TypeSet::ARTIFACT));
        for _ in 0..n {
            mtg_core::rules::draw_card(g, ctx.controller);
        }
    }
    fn rigs_first_coin_flip(&self, g: &Game, self_obj: ObjId, p: PlayerId) -> bool {
        g.controller(self_obj) == p
    }
}

/// The Gold Saucer: gamble a coin for a Treasure, or cash in two artifacts
/// for a card. The "{T}: Add {C}" half is data.
struct TheGoldSaucer;

fn is_artifact(g: &Game, o: ObjId) -> bool {
    g.card(o).types.has(TypeSet::ARTIFACT)
}

impl CardBehavior for TheGoldSaucer {
    fn abilities(&self, _g: &Game, _source: ObjId) -> Vec<AbilitySpec> {
        vec![
            AbilitySpec::new("{2}").tap(),
            AbilitySpec::new("{3}").tap().sac_others(is_artifact, 2),
        ]
    }
    fn resolve_activated(&self, g: &mut Game, index: usize, _source: ObjId, ctx: &ResolveCtx) {
        match index {
            0 => {
                if mtg_core::rules::flip_coins(g, ctx.controller, 1) == 1 {
                    apply_effect(
                        g,
                        ctx,
                        &Effect::CreateToken { card_name: "Treasure", count: 1, who: Scope::You },
                    );
                }
            }
            1 => {
                mtg_core::rules::draw_card(g, ctx.controller);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_core::constraint::ConstraintSet;
    use mtg_core::ids::{ZoneKey, ZoneKind};
    use mtg_core::movegen::{apply_action, legal_actions, Action};

    fn fin() -> crate::CardSet {
        // data/fin.cards is tracked in the repo; see the module docs for how
        // to regenerate it from a Scryfall dump.
        let set = load_from_disk().expect("engine/data/fin.cards missing from the checkout");
        assert!(is_populated(&set));
        set
    }

    fn game(set: &crate::CardSet) -> Game {
        Game::new(set.db.clone(), set.behaviors.clone())
    }

    fn put(g: &mut Game, set: &crate::CardSet, name: &str, p: PlayerId) -> ObjId {
        let id = set.db.find_by_name(name).unwrap_or_else(|| panic!("no card {name}"));
        let o = g.create_object(id, p, ZoneKey::new(ZoneKind::Battlefield, p), false);
        g.clear_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        o
    }

    /// Advance until someone has a real decision, resolving pending triggers.
    fn settle(g: &mut Game) {
        let c = ConstraintSet::new();
        mtg_core::rules::advance_to_decision(g, &c);
    }

    /// Drive the game until the stack and pending triggers are empty, taking
    /// the first non-pass action at forced choices (trigger ordering) and
    /// passing otherwise. Panics rather than looping forever.
    fn resolve_stack(g: &mut Game) {
        let c = ConstraintSet::new();
        for _ in 0..64 {
            let stack_empty = g.stack().is_empty()
                && g.zone(ZoneKind::PendingTrigger, PlayerId::P0).is_empty()
                && g.zone(ZoneKind::PendingTrigger, PlayerId::P1).is_empty();
            if stack_empty {
                return;
            }
            if !mtg_core::rules::advance_to_decision(g, &c) {
                return;
            }
            let actions = legal_actions(g, &c);
            // Forced decisions (trigger ordering, owed targets, suspended
            // picks) take their first offering; otherwise pass. Never apply a
            // pass that was not actually offered.
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::OrderTriggers(_)))
                .or_else(|| actions.iter().find(|a| matches!(a, Action::PassPriority)))
                .cloned()
                .unwrap_or_else(|| actions[0].clone());
            apply_action(g, &choice);
        }
        {
            let c2 = ConstraintSet::new();
            let acts = legal_actions(g, &c2);
            panic!(
                "stack failed to empty: stack={:?} pending0={:?} pending1={:?} step={:?} prio={:?} actions={:?}",
                g.stack(),
                g.zone(ZoneKind::PendingTrigger, PlayerId::P0),
                g.zone(ZoneKind::PendingTrigger, PlayerId::P1),
                g.step,
                g.priority,
                acts.len()
            );
        }
    }

    #[test]
    fn set_loads_and_reports_honest_coverage() {
        let set = fin();
        let c = crate::SetCoverage::of(&set.db);
        // 307 fronts + 27 transform backs + 5 Adventure spell faces +
        // 5 basics + 13 token cards.
        assert_eq!(c.total, 357);
        // Every behavior entry marks its card verified; the data-only tier
        // brings the towns, Iron Giant, Goobbue Gardener and the basics.
        assert!(
            c.verified >= BEHAVIORS.len() + 16 + 6,
            "expected at least {} verified, got {}",
            BEHAVIORS.len() + 22,
            c.verified
        );
        // And the vast majority is still honestly unimplemented.
        assert!(!c.unimplemented.is_empty());
        eprintln!("FIN coverage: {}/{} verified", c.verified, c.total);
        eprintln!("unimplemented: {:?}", c.unimplemented);
    }

    #[test]
    fn town_duals_enter_tapped_and_produce_both_colors() {
        let set = fin();
        let id = set.db.find_by_name("Treno, Dark City").unwrap();
        let card = set.db.get(id);
        assert!(card.verified, "the Town cycle should be data-verified");
        assert!(card.enters_tapped);
        assert_eq!(card.produces_amount, 1);
        assert!(card.produces.has(Color::Blue) && card.produces.has(Color::Black));

        // Playing it actually arrives tapped.
        let mut g = game(&set);
        let o = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::PlayLand(o));
        assert!(g.has_flag(o, mtg_core::state::ObjFlags::TAPPED));
        g.assert_hash_consistent();
    }

    #[test]
    fn sephiroths_intervention_destroys_and_gains_life() {
        let set = fin();
        let mut g = game(&set);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1);

        let spell_id = set.db.find_by_name("Sephiroth's Intervention").unwrap();
        let b = set.behaviors.get(set.db.get(spell_id).behavior).unwrap();
        let spell = g.create_object(
            spell_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Stack, PlayerId::P0),
            false,
        );
        let before = g.players[PlayerId::P0.idx()].life;
        b.resolve(
            &mut g,
            &ResolveCtx {
                source: spell,
                controller: PlayerId::P0,
                targets: vec![mtg_core::effect::Target::Object(victim)],
                x: 0,
            },
        );
        assert!(!g.on_battlefield(victim), "creature should be destroyed");
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 2);
        g.assert_hash_consistent();
    }

    #[test]
    fn overkill_kills_via_toughness_reduction() {
        let set = fin();
        let mut g = game(&set);
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);

        let spell_id = set.db.find_by_name("Overkill").unwrap();
        let b = set.behaviors.get(set.db.get(spell_id).behavior).unwrap();
        let spell = g.create_object(
            spell_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Stack, PlayerId::P0),
            false,
        );
        b.resolve(
            &mut g,
            &ResolveCtx {
                source: spell,
                controller: PlayerId::P0,
                targets: vec![mtg_core::effect::Target::Object(victim)],
                x: 0,
            },
        );
        mtg_core::rules::state_based_actions(&mut g);
        assert!(!g.on_battlefield(victim), "-0/-9999 is lethal to a 4/4");
    }

    #[test]
    fn dwarven_castle_guard_leaves_a_hero_behind() {
        let set = fin();
        let mut g = game(&set);
        let guard = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P0);

        mtg_core::rules::destroy_permanent(&mut g, guard);
        settle(&mut g);

        let heroes = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Hero")
            .count();
        assert_eq!(heroes, 1, "dies-trigger should have made a Hero token");
        g.assert_hash_consistent();
    }

    #[test]
    fn jumbo_cactuar_attack_is_lethal_sized() {
        let set = fin();
        let mut g = game(&set);
        let cactuar = put(&mut g, &set, "Jumbo Cactuar", PlayerId::P0);

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![cactuar]));
        settle(&mut g);

        let (p, _) = mtg_core::rules::derived_pt(&g, cactuar);
        assert_eq!(p, 10000, "1 base + 9999 from the trigger");
    }

    #[test]
    fn adventurers_inn_gains_life_when_played_as_a_land() {
        let set = fin();
        let mut g = game(&set);
        let id = set.db.find_by_name("Adventurer's Inn").unwrap();
        assert!(set.db.get(id).produces_colorless, "mana half is data");

        let inn = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let before = g.players[PlayerId::P0.idx()].life;
        apply_action(&mut g, &Action::PlayLand(inn));
        settle(&mut g);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 2);
    }

    #[test]
    fn static_self_buffs_track_the_board() {
        let set = fin();
        let mut g = game(&set);

        // Gigantoad: 4/4, +2/+2 with seven lands.
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (4, 4));
        for _ in 0..7 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (6, 6));

        // Snow Villiers: power = your creature count (counting itself).
        let snow = put(&mut g, &set, "Snow Villiers", PlayerId::P0);
        assert_eq!(mtg_core::rules::derived_pt(&g, snow), (2, 3), "Snow + Gigantoad");

        // An opponent's board must not feed either count.
        put(&mut g, &set, "Iron Giant", PlayerId::P1);
        assert_eq!(mtg_core::rules::derived_pt(&g, snow), (2, 3));
    }

    /// Cast a spell behavior directly with the given targets.
    fn resolve_spell(g: &mut Game, set: &crate::CardSet, name: &str, targets: Vec<Target>) {
        let id = set.db.find_by_name(name).unwrap_or_else(|| panic!("no card {name}"));
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Stack, PlayerId::P0), false);
        b.resolve(&mut *g, &ResolveCtx { source: spell, controller: PlayerId::P0, targets, x: 0 });
        // Spent: to the graveyard, exactly as resolve_top would finish it.
        // Left on the stack it would resolve a second time on the next advance.
        g.move_to_zone(spell, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0));
    }

    #[test]
    fn blitzball_shot_pumps_and_grants_trample() {
        let set = fin();
        let mut g = game(&set);
        let bear = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        resolve_spell(&mut g, &set, "Blitzball Shot", vec![Target::Object(bear)]);
        assert_eq!(mtg_core::rules::derived_pt(&g, bear), (7, 7));
        assert!(g.keywords(bear).has(Keywords::TRAMPLE));
    }

    #[test]
    fn magic_damper_untaps_and_protects() {
        let set = fin();
        let mut g = game(&set);
        let c = put(&mut g, &set, "Scorpion Sentinel", PlayerId::P0);
        g.add_flag(c, mtg_core::state::ObjFlags::TAPPED);
        resolve_spell(&mut g, &set, "Magic Damper", vec![Target::Object(c)]);
        assert!(!g.has_flag(c, mtg_core::state::ObjFlags::TAPPED));
        assert!(g.keywords(c).has(Keywords::HEXPROOF));
        assert_eq!(mtg_core::rules::derived_pt(&g, c), (2, 5));
    }

    #[test]
    fn magic_damper_cannot_target_opponents_creatures() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let id = set.db.find_by_name("Magic Damper").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let reqs = b.targets(&g, ObjId(0));
        let targets = mtg_core::movegen::legal_targets_for(&g, &reqs[0], PlayerId::P0);
        assert!(targets.is_empty(), "'you control' must exclude P1's creatures");
    }

    #[test]
    fn eject_cannot_be_countered_and_bounces() {
        let set = fin();
        assert!(set.db.get(set.db.find_by_name("Eject").unwrap()).cant_be_countered);
        let mut g = game(&set);
        let bear = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let hand_before = g.hand(PlayerId::P0).len();
        resolve_spell(&mut g, &set, "Eject", vec![Target::Object(bear)]);
        assert_eq!(g.zone_of(bear), ZoneKind::Hand);
        // Drawing from an empty library sets the pending-loss flag rather than
        // drawing; either way the draw was attempted.
        assert!(
            g.hand(PlayerId::P0).len() == hand_before + 1
                || g.players[PlayerId::P0.idx()].drew_from_empty
        );
    }

    #[test]
    fn shinra_reinforcements_mills_and_gains() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        for _ in 0..5 {
            g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        let before = g.players[PlayerId::P0.idx()].life;
        let id = set.db.find_by_name("Shinra Reinforcements").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let c = put(&mut g, &set, "Shinra Reinforcements", PlayerId::P0);
        b.resolve_trigger(
            &mut g,
            TriggerKind::EntersBattlefield,
            c,
            &ResolveCtx { source: c, controller: PlayerId::P0, targets: vec![], x: 0 },
        );
        assert_eq!(g.zone(ZoneKind::Graveyard, PlayerId::P0).len(), 3);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 3);
    }

    #[test]
    fn fight_on_returns_only_creature_cards() {
        let set = fin();
        let mut g = game(&set);
        // A creature card and a land card in the graveyard.
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let forest_id = set.db.find_by_name("Forest").unwrap();
        let toad =
            g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        let forest =
            g.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);

        let id = set.db.find_by_name("Fight On!").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        assert!(b.target_legal(&g, ObjId(0), 0, Target::Object(toad)));
        assert!(!b.target_legal(&g, ObjId(0), 0, Target::Object(forest)), "lands are not creature cards");

        resolve_spell(&mut g, &set, "Fight On!", vec![Target::Object(toad), Target::None]);
        assert_eq!(g.zone_of(toad), ZoneKind::Hand);
        assert_eq!(g.zone_of(forest), ZoneKind::Graveyard);
    }

    #[test]
    fn moogles_valor_makes_a_token_per_creature() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Gigantoad", PlayerId::P0);
        put(&mut g, &set, "Iron Giant", PlayerId::P0);
        resolve_spell(&mut g, &set, "Moogles' Valor", vec![]);
        let moogles = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Moogle")
            .count();
        assert_eq!(moogles, 2);
        // Everything you control is indestructible until end of turn.
        for o in g.permanents_of(PlayerId::P0).collect::<Vec<_>>() {
            assert!(g.keywords(o).has(Keywords::INDESTRUCTIBLE));
        }
    }

    #[test]
    fn slash_of_light_counts_creatures_and_equipment() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Gigantoad", PlayerId::P0);
        put(&mut g, &set, "Iron Giant", PlayerId::P0);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        resolve_spell(&mut g, &set, "Slash of Light", vec![Target::Object(victim)]);
        assert_eq!(g.objects.damage[victim.idx()], 2, "2 creatures + 0 Equipment");
    }

    #[test]
    fn judgment_bolt_hits_creature_and_controller() {
        let set = fin();
        let mut g = game(&set);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let before = g.players[PlayerId::P1.idx()].life;
        resolve_spell(&mut g, &set, "Judgment Bolt", vec![Target::Object(victim)]);
        assert_eq!(g.objects.damage[victim.idx()], 5);
        assert_eq!(g.players[PlayerId::P1.idx()].life, before, "no Equipment: X = 0");
    }

    #[test]
    fn evil_reawakened_reanimates_with_counters() {
        let set = fin();
        let mut g = game(&set);
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let toad =
            g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        resolve_spell(&mut g, &set, "Evil Reawakened", vec![Target::Object(toad)]);
        assert!(g.on_battlefield(toad));
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (6, 6), "4/4 plus two +1/+1 counters");
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::SUMMONING_SICK));
    }

    #[test]
    fn relms_sketching_copies_a_permanent() {
        let set = fin();
        let mut g = game(&set);
        let original = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        resolve_spell(&mut g, &set, "Relm's Sketching", vec![Target::Object(original)]);
        let copies = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Gigantoad")
            .count();
        assert_eq!(copies, 1, "the copy is yours even though the original is theirs");
        g.assert_hash_consistent();
    }

    #[test]
    fn xande_counts_noncreature_nonland_graveyard_cards() {
        let set = fin();
        let mut g = game(&set);
        let xande = put(&mut g, &set, "Xande, Dark Mage", PlayerId::P0);
        assert_eq!(mtg_core::rules::derived_pt(&g, xande), (3, 3));
        // An instant in the graveyard counts; a creature and a land do not.
        for name in ["Overkill", "Gigantoad", "Forest"] {
            let id = set.db.find_by_name(name).unwrap();
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        }
        assert_eq!(mtg_core::rules::derived_pt(&g, xande), (4, 4));
    }

    #[test]
    fn cloud_of_darkness_shrinks_by_graveyard_size() {
        let set = fin();
        let mut g = game(&set);
        // Two permanent cards and one instant in the graveyard: X = 2.
        for name in ["Gigantoad", "Iron Giant", "Overkill"] {
            let id = set.db.find_by_name(name).unwrap();
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        }
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let cloud = put(&mut g, &set, "Cloud of Darkness", PlayerId::P0);
        let id = set.db.find_by_name("Cloud of Darkness").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        b.resolve_trigger(
            &mut g,
            TriggerKind::EntersBattlefield,
            cloud,
            &ResolveCtx {
                source: cloud,
                controller: PlayerId::P0,
                targets: vec![Target::Object(victim)],
                x: 0,
            },
        );
        assert_eq!(mtg_core::rules::derived_pt(&g, victim), (2, 2), "4/4 minus X=2");
    }

    #[test]
    fn rufus_shinra_makes_darkstar_only_once() {
        let set = fin();
        let mut g = game(&set);
        let rufus = put(&mut g, &set, "Rufus Shinra", PlayerId::P0);
        let id = set.db.find_by_name("Rufus Shinra").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: rufus, controller: PlayerId::P0, targets: vec![], x: 0 };
        b.resolve_trigger(&mut g, TriggerKind::Attacks, rufus, &ctx);
        b.resolve_trigger(&mut g, TriggerKind::Attacks, rufus, &ctx);
        let darkstars = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Darkstar")
            .count();
        assert_eq!(darkstars, 1, "the intervening 'if' stops a second Darkstar");
    }

    #[test]
    fn casting_a_noncreature_spell_fires_prowess_and_watchers() {
        let set = fin();
        let mut g = game(&set);
        // Queen Brahne has printed prowess; the Wizard token watches casts.
        let brahne = put(&mut g, &set, "Queen Brahne", PlayerId::P0);
        let wizard_id = set.db.find_by_name("Wizard").unwrap();
        let wizard = g.create_object(
            wizard_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            true,
        );
        // Mana to pay for Overkill ({2}{B}).
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let overkill = set.db.find_by_name("Overkill").unwrap();
        let spell =
            g.create_object(overkill, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let cast = actions
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(victim)]))
            .expect("Overkill should be castable at the opposing creature")
            .clone();
        let p1_life = g.players[PlayerId::P1.idx()].life;
        apply_action(&mut g, &cast);

        // Prowess applied immediately on cast.
        assert_eq!(mtg_core::rules::derived_pt(&g, brahne), (3, 2), "prowess +1/+1");
        // The Wizard's trigger is queued, and resolves after the spell.
        settle(&mut g);
        assert_eq!(
            g.players[PlayerId::P1.idx()].life,
            p1_life - 1,
            "Wizard token pinged the opponent"
        );
        assert!(!g.on_battlefield(victim), "Overkill resolved too");
        let _ = wizard;
        g.assert_hash_consistent();
    }

    #[test]
    fn tellah_scales_with_mana_spent() {
        let set = fin();
        let mut g = game(&set);
        let tellah = put(&mut g, &set, "Tellah, Great Sage", PlayerId::P0);
        let id = set.db.find_by_name("Tellah, Great Sage").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let p1_life = g.players[PlayerId::P1.idx()].life;

        // A cheap spell: token only.
        let ctx1 = ResolveCtx { source: tellah, controller: PlayerId::P0, targets: vec![], x: 2 };
        b.resolve_trigger(&mut g, TriggerKind::CastNoncreature, tellah, &ctx1);
        assert!(g.on_battlefield(tellah));

        // An eight-mana spell: sacrifice and burn for eight.
        let ctx8 = ResolveCtx { source: tellah, controller: PlayerId::P0, targets: vec![], x: 8 };
        b.resolve_trigger(&mut g, TriggerKind::CastNoncreature, tellah, &ctx8);
        assert!(!g.on_battlefield(tellah), "Tellah is sacrificed at eight mana");
        assert_eq!(g.players[PlayerId::P1.idx()].life, p1_life - 8);
        let heroes = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Hero")
            .count();
        assert_eq!(heroes, 2, "one Hero per trigger");
    }

    #[test]
    fn shantotto_pumps_by_mana_spent() {
        let set = fin();
        let mut g = game(&set);
        let shantotto = put(&mut g, &set, "Shantotto, Tactician Magician", PlayerId::P0);
        let id = set.db.find_by_name("Shantotto, Tactician Magician").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: shantotto, controller: PlayerId::P0, targets: vec![], x: 5 };
        b.resolve_trigger(&mut g, TriggerKind::CastNoncreature, shantotto, &ctx);
        assert_eq!(mtg_core::rules::derived_pt(&g, shantotto), (5, 4), "0/4 plus +5/+0");
    }

    #[test]
    fn circle_of_power_buffs_wizards_only() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        for _ in 0..4 {
            g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let before = g.players[PlayerId::P0.idx()].life;
        resolve_spell(&mut g, &set, "Circle of Power", vec![]);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before - 2);
        assert_eq!(g.hand(PlayerId::P0).len(), 2);
        let wizard = g
            .permanents_of(PlayerId::P0)
            .find(|o| set.db.get(g.objects.card[o.idx()]).name == "Wizard")
            .expect("token created");
        assert_eq!(mtg_core::rules::derived_pt(&g, wizard), (1, 1), "0/1 plus +1/+0");
        assert!(g.keywords(wizard).has(Keywords::LIFELINK));
        assert!(!g.keywords(toad).has(Keywords::LIFELINK), "non-Wizards untouched");
    }

    #[test]
    fn coeurl_activates_through_movegen() {
        let set = fin();
        let mut g = game(&set);
        let coeurl = put(&mut g, &set, "Coeurl", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let act = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == coeurl && targets.as_slice() == [Target::Object(victim)]))
            .expect("Coeurl's ability should be activatable")
            .clone();
        apply_action(&mut g, &act);
        assert!(g.has_flag(coeurl, mtg_core::state::ObjFlags::TAPPED), "cost paid on activation");
        // Resolve the ability without advancing into the next turn, whose
        // untap step would hide the evidence.
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.has_flag(victim, mtg_core::state::ObjFlags::TAPPED), "resolved off the stack");
        g.assert_hash_consistent();
    }

    #[test]
    fn coeurl_needs_mana_and_untapped_self() {
        let set = fin();
        let mut g = game(&set);
        let coeurl = put(&mut g, &set, "Coeurl", PlayerId::P0);
        put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        // No mana: no activation.
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::ActivateAbility { .. })),
            "unpayable ability must not be offered"
        );
        // Mana but tapped: still no activation.
        put(&mut g, &set, "Plains", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        g.add_flag(coeurl, mtg_core::state::ObjFlags::TAPPED);
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::ActivateAbility { .. })),
            "a tapped source cannot pay {{T}}"
        );
    }

    #[test]
    fn ahriman_sacrifices_another_to_draw() {
        let set = fin();
        let mut g = game(&set);
        let ahriman = put(&mut g, &set, "Ahriman", PlayerId::P0);
        let fodder = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let forest = set.db.find_by_name("Forest").unwrap();
        g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let act = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, sacrifice, .. }
                if *source == ahriman && sacrifice.as_slice() == [fodder]))
            .expect("sacrifice choice enumerated")
            .clone();
        apply_action(&mut g, &act);
        assert!(!g.on_battlefield(fodder), "cost sacrificed at activation");
        settle(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "drew on resolution");
        // Ahriman cannot sacrifice itself: no action offered with only itself.
        let solo_actions = legal_actions(&g, &c);
        assert!(
            !solo_actions.iter().any(|a| matches!(a, Action::ActivateAbility { sacrifice, .. }
                if sacrifice.contains(&ahriman))),
            "'another' excludes the source"
        );
    }

    #[test]
    fn blazing_bomb_blow_up_is_sorcery_only_and_uses_its_power() {
        let set = fin();
        let mut g = game(&set);
        let bomb = put(&mut g, &set, "Blazing Bomb", PlayerId::P0);
        g.add_plus_counters(bomb, 2); // grown by its cast trigger, say
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);

        // Not activatable at instant speed (opponent's turn).
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P1);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::ActivateAbility { .. })),
            "sorcery-only ability off-turn"
        );

        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let actions = legal_actions(&g, &c);
        let act = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == bomb && targets.as_slice() == [Target::Object(victim)]))
            .expect("Blow Up available on own main phase")
            .clone();
        apply_action(&mut g, &act);
        assert!(!g.on_battlefield(bomb), "sacrificed as a cost");
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.objects.damage[victim.idx()], 3, "1 base power + 2 counters");
    }

    #[test]
    fn ring_of_the_lucii_mana_is_data_and_ability_costs_life() {
        let set = fin();
        let ring_id = set.db.find_by_name("Ring of the Lucii").unwrap();
        let card = set.db.get(ring_id);
        assert!(card.produces_colorless);
        assert_eq!(card.produces_amount, 2, "{{T}}: Add {{C}}{{C}}");

        let mut g = game(&set);
        let ring = put(&mut g, &set, "Ring of the Lucii", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let before = g.players[PlayerId::P0.idx()].life;
        let actions = legal_actions(&g, &c);
        let act = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == ring && targets.as_slice() == [Target::Object(toad)]))
            .expect("ability available")
            .clone();
        apply_action(&mut g, &act);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before - 1, "paid 1 life");
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED));
    }

    #[test]
    fn treasure_taps_for_any_color_and_dies() {
        let set = fin();
        let mut g = game(&set);
        // A Treasure plus one Swamp can pay Overkill's {2}{B}? No — one
        // Treasure is one mana. Two Treasures plus a Swamp cover it.
        let treasure_id = set.db.find_by_name("Treasure").unwrap();
        let t1 = g.create_object(treasure_id, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), true);
        let t2 = g.create_object(treasure_id, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), true);
        put(&mut g, &set, "Swamp", PlayerId::P0);
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let overkill = set.db.find_by_name("Overkill").unwrap();
        let spell = g.create_object(overkill, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let cast = actions
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(victim)]))
            .expect("castable via Treasures")
            .clone();
        apply_action(&mut g, &cast);
        assert!(!g.on_battlefield(t1) && !g.on_battlefield(t2), "Treasures consumed");
        settle(&mut g);
        assert!(!g.on_battlefield(victim));
        g.assert_hash_consistent();
    }

    #[test]
    fn undercity_dire_rat_leaves_a_treasure() {
        let set = fin();
        let mut g = game(&set);
        let rat = put(&mut g, &set, "Undercity Dire Rat", PlayerId::P0);
        mtg_core::rules::destroy_permanent(&mut g, rat);
        settle(&mut g);
        let treasures = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Treasure")
            .count();
        assert_eq!(treasures, 1);
    }

    #[test]
    fn job_select_equipment_enters_with_a_hero_attached() {
        let set = fin();
        let mut g = game(&set);
        let rod = put(&mut g, &set, "Black Mage's Rod", PlayerId::P0);
        let id = set.db.find_by_name("Black Mage's Rod").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        b.resolve_trigger(
            &mut g,
            TriggerKind::EntersBattlefield,
            rod,
            &ResolveCtx { source: rod, controller: PlayerId::P0, targets: vec![], x: 0 },
        );
        let hero = g
            .permanents_of(PlayerId::P0)
            .find(|o| set.db.get(g.objects.card[o.idx()]).name == "Hero")
            .expect("Job select made a Hero");
        assert_eq!(g.objects.attached_to[rod.idx()], hero);
        // +1/+0 and Wizard-ness flow to the Hero.
        assert_eq!(mtg_core::rules::derived_pt(&g, hero), (2, 1));
        assert!(has_subtype(&g, hero, "Wizard"), "granted class subtype");
        // The rod's cast trigger pings through the equipped creature.
        let p1 = g.players[PlayerId::P1.idx()].life;
        b.resolve_trigger(
            &mut g,
            TriggerKind::CastNoncreature,
            rod,
            &ResolveCtx { source: rod, controller: PlayerId::P0, targets: vec![], x: 2 },
        );
        assert_eq!(g.players[PlayerId::P1.idx()].life, p1 - 1);
    }

    #[test]
    fn equip_moves_the_equipment_at_sorcery_speed() {
        let set = fin();
        let mut g = game(&set);
        let sword = put(&mut g, &set, "Warrior's Sword", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        for _ in 0..5 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let equip = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == sword && targets.as_slice() == [Target::Object(toad)]))
            .expect("equip available")
            .clone();
        apply_action(&mut g, &equip);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.objects.attached_to[sword.idx()], toad);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (7, 6), "4/4 plus +3/+2");
        assert!(has_subtype(&g, toad, "Warrior"));

        // Equipment coming unattached when the creature dies.
        mtg_core::rules::destroy_permanent(&mut g, toad);
        mtg_core::rules::state_based_actions(&mut g);
        assert!(g.on_battlefield(sword), "equipment survives its bearer");
        assert!(g.objects.attached_to[sword.idx()].is_none(), "and unattaches");
    }

    #[test]
    fn dragoons_lance_grants_flying_only_on_your_turn() {
        let set = fin();
        let mut g = game(&set);
        let lance = put(&mut g, &set, "Dragoon's Lance", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_attached_to(lance, toad);
        g.set_active(PlayerId::P0);
        assert!(mtg_core::rules::derived_keywords(&g, toad).has(Keywords::FLYING));
        g.set_active(PlayerId::P1);
        assert!(!mtg_core::rules::derived_keywords(&g, toad).has(Keywords::FLYING));
    }

    #[test]
    fn ultima_weapon_attack_trigger_fires_from_the_equipment() {
        let set = fin();
        let mut g = game(&set);
        let weapon = put(&mut g, &set, "Ultima Weapon", PlayerId::P0);
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        g.set_attached_to(weapon, bearer);
        assert_eq!(mtg_core::rules::derived_pt(&g, bearer), (11, 11));

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![bearer]));
        settle(&mut g);
        assert!(!g.on_battlefield(victim), "the weapon's trigger destroyed it");
    }

    #[test]
    fn machinists_arsenal_counts_artifacts() {
        let set = fin();
        let mut g = game(&set);
        let arsenal = put(&mut g, &set, "Machinist's Arsenal", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_attached_to(arsenal, toad);
        // The arsenal itself is an artifact: 4/4 + 2/2.
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (6, 6));
        put(&mut g, &set, "Ring of the Lucii", PlayerId::P0);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (8, 8));
    }

    #[test]
    fn landfall_fires_when_a_land_is_played() {
        let set = fin();
        let mut g = game(&set);
        let chocobo = put(&mut g, &set, "Sazh's Chocobo", PlayerId::P0);
        let sabotender = put(&mut g, &set, "Sabotender", PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        let land = g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let p1 = g.players[PlayerId::P1.idx()].life;
        apply_action(&mut g, &Action::PlayLand(land));
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[chocobo.idx()], 1, "Chocobo grew");
        assert_eq!(g.players[PlayerId::P1.idx()].life, p1 - 1, "Sabotender pinged");
        // An opponent's land does nothing for them.
        let land2 = g.create_object(forest, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);
        g.set_active(PlayerId::P1);
        g.set_priority(PlayerId::P1);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        apply_action(&mut g, &Action::PlayLand(land2));
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[chocobo.idx()], 1, "not your land, no landfall");
        let _ = sabotender;
    }

    #[test]
    fn loporrit_scout_sees_other_creatures_enter() {
        let set = fin();
        let mut g = game(&set);
        let scout = put(&mut g, &set, "Loporrit Scout", PlayerId::P0);
        // A token entering counts.
        resolve_spell(&mut g, &set, "Moogles' Valor", vec![]);
        resolve_stack(&mut g);
        let (p, t) = mtg_core::rules::derived_pt(&g, scout);
        assert_eq!((p, t), (4, 3), "3/2 plus +1/+1 from the Moogle entering");
    }

    #[test]
    fn minwu_and_excalibur_watch_life_gain() {
        let set = fin();
        let mut g = game(&set);
        let minwu = put(&mut g, &set, "Minwu, White Mage", PlayerId::P0);
        let excalibur = put(&mut g, &set, "Excalibur II", PlayerId::P0);
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_attached_to(excalibur, bearer);

        mtg_core::rules::gain_life(&mut g, PlayerId::P0, 3);
        resolve_stack(&mut g);
        // Minwu is a Cleric: he grows himself.
        assert_eq!(g.objects.plus_counters[minwu.idx()], 1);
        assert_eq!(g.objects.plus_counters[excalibur.idx()], 1, "one charge counter");
        assert_eq!(mtg_core::rules::derived_pt(&g, bearer), (5, 5), "4/4 + one charge");
        // Opponent life gain is not yours.
        mtg_core::rules::gain_life(&mut g, PlayerId::P1, 3);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[minwu.idx()], 1);
    }

    #[test]
    fn al_bhed_salvagers_drain_on_your_deaths_only() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Al Bhed Salvagers", PlayerId::P0);
        let mine = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let theirs = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let p1 = g.players[PlayerId::P1.idx()].life;
        let p0 = g.players[PlayerId::P0.idx()].life;

        mtg_core::rules::destroy_permanent(&mut g, mine);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, p1 - 1);
        assert_eq!(g.players[PlayerId::P0.idx()].life, p0 + 1);

        mtg_core::rules::destroy_permanent(&mut g, theirs);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, p1 - 1, "their creature: no drain");
    }

    #[test]
    fn sephiroth_planets_heir_full_text() {
        let set = fin();
        let mut g = game(&set);
        let weenie = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // 2/1
        let big = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let seph_id = set.db.find_by_name("Sephiroth, Planet's Heir").unwrap();
        let seph = put(&mut g, &set, "Sephiroth, Planet's Heir", PlayerId::P0);
        let b = set.behaviors.get(set.db.get(seph_id).behavior).unwrap();
        let ctx = ResolveCtx { source: seph, controller: PlayerId::P0, targets: vec![], x: 0 };
        b.resolve_trigger(&mut g, TriggerKind::EntersBattlefield, seph, &ctx);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(weenie), "-2/-2 kills the 2/1");
        assert!(g.on_battlefield(big), "the 6/6 survives at 4/4");
        // The 2/1's death (an opposing creature) already fed a counter, and
        // the Guard's own dies-trigger made P1 a Hero.
        assert_eq!(g.objects.plus_counters[seph.idx()], 1);
    }

    #[test]
    fn combat_damage_to_player_draws_through_ultimecia_and_thiefs_knife() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Ultimecia, Temporal Threat", PlayerId::P0);
        let knife = put(&mut g, &set, "Thief's Knife", PlayerId::P0);
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let bystander = put(&mut g, &set, "Iron Giant", PlayerId::P0);
        g.set_attached_to(knife, bearer);
        let forest = set.db.find_by_name("Forest").unwrap();
        for _ in 0..4 {
            g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![bearer, bystander]));
        // Drive to the end of combat: take forced choices, pass otherwise.
        let c = ConstraintSet::new();
        let mut fuel = 200;
        while g.step != mtg_core::ids::Step::PostCombatMain
            && !g.is_game_over()
            && fuel > 0
        {
            if !mtg_core::rules::advance_to_decision(&mut g, &c) {
                break;
            }
            let actions = legal_actions(&g, &c);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::OrderTriggers(_)))
                .cloned()
                .unwrap_or(Action::PassPriority);
            apply_action(&mut g, &choice);
            fuel -= 1;
        }
        // Two players hits: Ultimecia draws once per damaging creature (two),
        // the knife draws once (its bearer only): 3 cards.
        assert_eq!(g.hand(PlayerId::P0).len(), 3);
    }

    /// Walk a saga through its chapters by cycling whole turns.
    fn pass_turn(g: &mut Game) {
        let c = ConstraintSet::new();
        let start_turn = g.turn;
        let mut fuel = 400;
        while g.turn == start_turn && !g.is_game_over() && fuel > 0 {
            if !mtg_core::rules::advance_to_decision(g, &c) {
                return;
            }
            let actions = legal_actions(g, &c);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::OrderTriggers(_) | Action::Discard(_)))
                .cloned()
                .unwrap_or(Action::PassPriority);
            apply_action(g, &choice);
            fuel -= 1;
        }
    }

    #[test]
    fn saga_walks_chapters_and_sacrifices_itself() {
        let set = fin();
        let mut g = game(&set);
        // Libraries so draw steps do not deck anyone.
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..10 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let others = put(&mut g, &set, "Gigantoad", PlayerId::P0);

        // Enter Choco/Mog during a main phase — past this turn's draw step —
        // through the real door so chapter I queues.
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let id = set.db.find_by_name("Summon: Choco/Mog").unwrap();
        let saga = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
        g.add_flag(saga, mtg_core::state::ObjFlags::SUMMONING_SICK);
        mtg_core::rules::on_permanent_entered(&mut g, saga);
        assert_eq!(g.objects.x_value[saga.idx()], 1, "enters with one lore counter");
        resolve_stack(&mut g);
        let (p, _) = mtg_core::rules::derived_pt(&g, others);
        assert_eq!(p, 5, "chapter I: other creatures +1/+0");

        // Chapters II..IV tick on P0's draw steps; after IV it is sacrificed.
        for _ in 0..2 {
            pass_turn(&mut g); // P1's turn
            pass_turn(&mut g); // P0's turn (draw -> lore)
        }
        assert!(g.on_battlefield(saga), "three lore: still around");
        pass_turn(&mut g);
        pass_turn(&mut g);
        assert!(!g.on_battlefield(saga), "after chapter IV it is sacrificed");
        assert_eq!(g.zone_of(saga), ZoneKind::Graveyard);
    }

    #[test]
    fn odin_zantetsuken_wins_after_chapter_two() {
        let set = fin();
        let mut g = game(&set);
        let id = set.db.find_by_name("Summon: Primal Odin").unwrap();
        let odin = put(&mut g, &set, "Summon: Primal Odin", PlayerId::P0);
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: odin, controller: PlayerId::P0, targets: vec![], x: odin.0 as u32 };

        // Lore 1: combat damage is ordinary.
        g.set_x_value(odin, 1);
        b.resolve_trigger(&mut g, TriggerKind::CombatDamageToPlayer, odin, &ctx);
        assert!(!g.players[PlayerId::P1.idx()].lost);

        // Lore 2: Zantetsuken.
        g.set_x_value(odin, 2);
        b.resolve_trigger(&mut g, TriggerKind::CombatDamageToPlayer, odin, &ctx);
        assert!(g.players[PlayerId::P1.idx()].lost, "that player loses the game");
    }

    #[test]
    fn bahamut_mega_flare_counts_other_permanents() {
        let set = fin();
        let mut g = game(&set);
        let id = set.db.find_by_name("Summon: Bahamut").unwrap();
        let bahamut = put(&mut g, &set, "Summon: Bahamut", PlayerId::P0);
        put(&mut g, &set, "Iron Giant", PlayerId::P0); // mv 7
        put(&mut g, &set, "Gigantoad", PlayerId::P0); // mv 4
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let before = g.players[PlayerId::P1.idx()].life;
        b.resolve_trigger(
            &mut g,
            TriggerKind::Chapter,
            bahamut,
            &ResolveCtx { source: bahamut, controller: PlayerId::P0, targets: vec![], x: 4 },
        );
        assert_eq!(g.players[PlayerId::P1.idx()].life, before - 11, "7 + 4, not Bahamut's own 9");
    }

    #[test]
    fn titan_reanimates_lands_tapped() {
        let set = fin();
        let mut g = game(&set);
        let id = set.db.find_by_name("Summon: Titan").unwrap();
        let titan = put(&mut g, &set, "Summon: Titan", PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        let dead_land =
            g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        b.resolve_trigger(
            &mut g,
            TriggerKind::Chapter,
            titan,
            &ResolveCtx { source: titan, controller: PlayerId::P0, targets: vec![], x: 2 },
        );
        assert!(g.on_battlefield(dead_land));
        assert!(g.has_flag(dead_land, mtg_core::state::ObjFlags::TAPPED));
    }

    #[test]
    fn exdeath_transforms_and_grows() {
        let set = fin();
        let mut g = game(&set);
        let exdeath = put(&mut g, &set, "Exdeath, Void Warlock", PlayerId::P0);
        let id = set.db.find_by_name("Exdeath, Void Warlock").unwrap();
        assert!(set.db.get(id).transforms_into.is_some(), "link imported");
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();

        // Five permanents in the graveyard: no transform yet.
        let toad = set.db.find_by_name("Gigantoad").unwrap();
        for _ in 0..5 {
            g.create_object(toad, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        }
        g.set_active(PlayerId::P0);
        let ctx = ResolveCtx { source: exdeath, controller: PlayerId::P0, targets: vec![], x: 0 };
        b.resolve_trigger(&mut g, TriggerKind::EndStep, exdeath, &ctx);
        assert_eq!(set.db.get(g.objects.card[exdeath.idx()]).name, "Exdeath, Void Warlock");

        // The sixth flips him.
        g.create_object(toad, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        b.resolve_trigger(&mut g, TriggerKind::EndStep, exdeath, &ctx);
        assert_eq!(
            set.db.get(g.objects.card[exdeath.idx()]).name,
            "Neo Exdeath, Dimension's End"
        );
        // Power = graveyard permanents (6), toughness printed 3, trample data.
        assert_eq!(mtg_core::rules::derived_pt(&g, exdeath), (6, 3));
        assert!(g.keywords(exdeath).has(Keywords::TRAMPLE));
        g.assert_hash_consistent();
    }

    #[test]
    fn dark_confidant_taxes_the_draw() {
        let set = fin();
        let mut g = game(&set);
        let bob = put(&mut g, &set, "Dark Confidant", PlayerId::P0);
        let giant = set.db.find_by_name("Iron Giant").unwrap(); // mv 7
        g.create_object(giant, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        g.set_active(PlayerId::P0);
        let before = g.players[PlayerId::P0.idx()].life;
        let id = set.db.find_by_name("Dark Confidant").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        b.resolve_trigger(
            &mut g,
            TriggerKind::Upkeep,
            bob,
            &ResolveCtx { source: bob, controller: PlayerId::P0, targets: vec![], x: 0 },
        );
        assert_eq!(g.hand(PlayerId::P0).len(), 1);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before - 7);
    }

    #[test]
    fn tifa_doubles_and_cactuar_bounces() {
        let set = fin();
        let mut g = game(&set);
        let tifa = put(&mut g, &set, "Tifa Lockhart", PlayerId::P0);
        let id = set.db.find_by_name("Tifa Lockhart").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: tifa, controller: PlayerId::P0, targets: vec![], x: 0 };
        b.resolve_trigger(&mut g, TriggerKind::YourLandEnters, tifa, &ctx);
        assert_eq!(mtg_core::rules::derived_pt(&g, tifa).0, 2, "1 doubled");
        b.resolve_trigger(&mut g, TriggerKind::YourLandEnters, tifa, &ctx);
        assert_eq!(mtg_core::rules::derived_pt(&g, tifa).0, 4, "2 doubled again");

        // Cactuar: sick means it stays, unsick means it bounces.
        let cactuar = {
            let cid = set.db.find_by_name("Cactuar").unwrap();
            let o = g.create_object(cid, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), false);
            g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
            o
        };
        let cb = set.behaviors.get(set.db.get(set.db.find_by_name("Cactuar").unwrap()).behavior).unwrap();
        g.set_active(PlayerId::P0);
        let cctx = ResolveCtx { source: cactuar, controller: PlayerId::P0, targets: vec![], x: 0 };
        cb.resolve_trigger(&mut g, TriggerKind::EndStep, cactuar, &cctx);
        assert!(g.on_battlefield(cactuar), "entered this turn: stays");
        g.clear_flag(cactuar, mtg_core::state::ObjFlags::SUMMONING_SICK);
        cb.resolve_trigger(&mut g, TriggerKind::EndStep, cactuar, &cctx);
        assert_eq!(g.zone_of(cactuar), ZoneKind::Hand, "older Cactuar goes home");
    }

    #[test]
    fn youre_not_alone_scales_with_board() {
        let set = fin();
        let mut g = game(&set);
        let target = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        resolve_spell(&mut g, &set, "You're Not Alone", vec![Target::Object(target)]);
        assert_eq!(mtg_core::rules::derived_pt(&g, target), (6, 6), "+2/+2 with one creature");
        put(&mut g, &set, "Iron Giant", PlayerId::P0);
        put(&mut g, &set, "Iron Giant", PlayerId::P0);
        resolve_spell(&mut g, &set, "You're Not Alone", vec![Target::Object(target)]);
        assert_eq!(mtg_core::rules::derived_pt(&g, target), (10, 10), "+4/+4 with three");
    }

    #[test]
    fn instant_ramen_full_card() {
        let set = fin();
        assert!(set.db.get(set.db.find_by_name("Instant Ramen").unwrap()).keywords.has(Keywords::FLASH));
        let mut g = game(&set);
        let ramen = put(&mut g, &set, "Instant Ramen", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let before = g.players[PlayerId::P0.idx()].life;
        let act = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ramen))
            .expect("sac ability available")
            .clone();
        apply_action(&mut g, &act);
        assert!(!g.on_battlefield(ramen));
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 3);
    }

    #[test]
    fn hecteyes_makes_the_opponent_choose_a_discard() {
        let set = fin();
        let mut g = game(&set);
        // Opponent holds two identical Forests and a Gigantoad.
        let forest = set.db.find_by_name("Forest").unwrap();
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        for _ in 0..2 {
            g.create_object(forest, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);
        }
        let toad_card =
            g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let hecteyes = put(&mut g, &set, "Hecteyes", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, hecteyes);

        let c = ConstraintSet::new();
        assert!(mtg_core::rules::advance_to_decision(&mut g, &c));
        let actions = legal_actions(&g, &c);
        // The decision belongs to the opponent, is choice-only, and the two
        // identical Forests collapse into one option: Forest-class + Gigantoad.
        assert_eq!(g.priority, PlayerId::P1, "the chooser holds the decision");
        assert_eq!(actions.len(), 2, "two classes of discard, no pass: {actions:?}");
        assert!(actions.iter().all(|a| matches!(a, Action::MakeChoice { .. })));

        let pick_toad = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: mtg_core::effect::Pick::Object(o), .. } if *o == toad_card))
            .unwrap()
            .clone();
        apply_action(&mut g, &pick_toad);
        assert_eq!(g.zone_of(toad_card), ZoneKind::Graveyard);
        assert_eq!(g.hand(PlayerId::P1).len(), 2);
        assert!(mtg_core::rules::pending_choice(&g).is_none(), "resolution finished");
        g.assert_hash_consistent();
    }

    #[test]
    fn ifrit_may_discard_includes_declining() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let ifrit = put(&mut g, &set, "Summon: G.F. Ifrit", PlayerId::P0);
        let id = set.db.find_by_name("Summon: G.F. Ifrit").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: ifrit, controller: PlayerId::P0, targets: vec![], x: 1 };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::Chapter, ifrit, &ctx);
        assert!(matches!(r, Resolution::NeedsChoice { player: PlayerId(0), .. }));
        let opts = b.choice_options(&g, ifrit, 0);
        assert!(opts.contains(&Pick::Decline), "'may' means declining is legal");
        // Decline: no draw, hand unchanged.
        let r = b.resume(&mut g, &ctx, 0, Pick::Decline);
        assert!(matches!(r, Resolution::Done));
        assert_eq!(g.hand(PlayerId::P0).len(), 1);
        // Take it: discard then draw.
        let hand_card = g.hand(PlayerId::P0)[0];
        let r = b.resume(&mut g, &ctx, 0, Pick::Object(hand_card));
        assert!(matches!(r, Resolution::Done));
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "discarded one, drew one");
        assert_eq!(g.zone_of(hand_card), ZoneKind::Graveyard);
    }

    #[test]
    fn anima_final_chapter_takes_their_pick_and_their_life() {
        let set = fin();
        let mut g = game(&set);
        let anima = put(&mut g, &set, "Summon: Anima", PlayerId::P0);
        let weenie = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);
        put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let before = g.players[PlayerId::P1.idx()].life;
        let id = set.db.find_by_name("Summon: Anima").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: anima, controller: PlayerId::P0, targets: vec![], x: 4 };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::Chapter, anima, &ctx);
        assert_eq!(g.players[PlayerId::P1.idx()].life, before - 3);
        assert!(matches!(r, Resolution::NeedsChoice { player: PlayerId(1), .. }));
        // The opponent sacrifices the cheap one, as they would.
        let r = b.resume(&mut g, &ctx, 0, Pick::Object(weenie));
        assert!(matches!(r, Resolution::Done));
        assert!(!g.on_battlefield(weenie));
    }

    #[test]
    fn qiqirn_cashout_discounts_by_towns() {
        let set = fin();
        let mut g = game(&set);
        let qiqirn = put(&mut g, &set, "Qiqirn Merchant", PlayerId::P0);
        let id = set.db.find_by_name("Qiqirn Merchant").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        assert_eq!(b.abilities(&g, qiqirn)[1].mana.generic, 7, "no Towns: full price");
        for _ in 0..3 {
            put(&mut g, &set, "Treno, Dark City", PlayerId::P0);
        }
        assert_eq!(b.abilities(&g, qiqirn)[1].mana.generic, 4, "three Towns: cost four");
    }

    #[test]
    fn surveil_offers_top_or_graveyard() {
        let set = fin();
        let mut g = game(&set);
        let pixie = put(&mut g, &set, "Il Mheg Pixie", PlayerId::P0);
        let giant = set.db.find_by_name("Iron Giant").unwrap();
        let top =
            g.create_object(giant, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let id = set.db.find_by_name("Il Mheg Pixie").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: pixie, controller: PlayerId::P0, targets: vec![], x: 0 };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::Attacks, pixie, &ctx);
        assert!(matches!(r, Resolution::NeedsChoice { player: PlayerId(0), .. }));
        assert_eq!(b.choice_options(&g, pixie, 0).len(), 2);
        // Bin it.
        b.resume(&mut g, &ctx, 0, Pick::Index(1));
        assert_eq!(g.zone_of(top), ZoneKind::Graveyard);
        // Keep the next one (empty library now: trigger is a no-op).
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::Attacks, pixie, &ctx);
        assert!(matches!(r, Resolution::Done), "empty library: nothing to surveil");
    }

    #[test]
    fn world_map_tutors_and_shuffles() {
        let set = fin();
        let mut g = game(&set);
        let map = put(&mut g, &set, "World Map", PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        let town = set.db.find_by_name("Treno, Dark City").unwrap();
        let giant = set.db.find_by_name("Iron Giant").unwrap();
        let f = g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let t = g.create_object(town, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        g.create_object(giant, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);

        let id = set.db.find_by_name("World Map").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        // Basic-only search: Forest and Decline, not the Town.
        let picks0 = b.choice_options(&g, map, 0);
        assert!(picks0.contains(&Pick::Object(f)));
        assert!(!picks0.contains(&Pick::Object(t)), "Towns are not basic");
        assert!(picks0.contains(&Pick::Decline), "a search may fail to find");
        // Any-land search sees both.
        assert!(b.choice_options(&g, map, 1).contains(&Pick::Object(t)));

        let ctx = ResolveCtx { source: map, controller: PlayerId::P0, targets: vec![], x: 0 };
        let r = b.resume(&mut g, &ctx, 0, Pick::Object(f));
        assert!(matches!(r, Resolution::Done));
        assert_eq!(g.zone_of(f), ZoneKind::Hand);
        assert_eq!(g.library(PlayerId::P0).len(), 2, "rest shuffled back");
        g.assert_hash_consistent();
    }

    #[test]
    fn sandworm_gives_the_victim_the_pick() {
        let set = fin();
        let mut g = game(&set);
        let worm = put(&mut g, &set, "Sandworm", PlayerId::P0);
        let land = put(&mut g, &set, "Treno, Dark City", PlayerId::P1);
        let forest = set.db.find_by_name("Forest").unwrap();
        let f = g.create_object(forest, PlayerId::P1, ZoneKey::new(ZoneKind::Library, PlayerId::P1), false);

        let id = set.db.find_by_name("Sandworm").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx {
            source: worm,
            controller: PlayerId::P0,
            targets: vec![Target::Object(land)],
            x: 0,
        };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::EntersBattlefield, worm, &ctx);
        assert!(!g.on_battlefield(land), "land destroyed");
        assert!(
            matches!(r, Resolution::NeedsChoice { player: PlayerId(1), .. }),
            "the land's controller chooses"
        );
        let picks = b.choice_options(&g, worm, 1);
        assert!(picks.contains(&Pick::Object(f)) && picks.contains(&Pick::Decline));
        b.resume(&mut g, &ctx, 1, Pick::Object(f));
        assert!(g.on_battlefield(f));
        assert!(g.has_flag(f, mtg_core::state::ObjFlags::TAPPED), "enters tapped");
        assert_eq!(g.controller(f), PlayerId::P1);
        g.assert_hash_consistent();
    }

    /// The bug this pins: with two legal targets, a trigger used to stack
    /// targetless and fizzle silently.
    #[test]
    fn trigger_targets_are_a_real_decision_with_two_options() {
        let set = fin();
        let mut g = game(&set);
        let weapon = put(&mut g, &set, "Ultima Weapon", PlayerId::P0);
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_attached_to(weapon, bearer);
        let v1 = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let v2 = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![bearer]));

        let c = ConstraintSet::new();
        assert!(mtg_core::rules::advance_to_decision(&mut g, &c));
        let actions = legal_actions(&g, &c);
        assert!(
            actions.iter().all(|a| matches!(a, Action::ChooseTriggerTargets { .. })),
            "the target choice preempts everything: {actions:?}"
        );
        assert_eq!(actions.len(), 2, "one per opposing creature");
        let pick_guard = actions
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(v2)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &pick_guard);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(v2), "chosen target destroyed");
        assert!(g.on_battlefield(v1), "the other survives");
        g.assert_hash_consistent();
    }

    #[test]
    fn decks_build_from_verified_cards_only() {
        let set = fin();
        for (name, list) in ALL_DECKS {
            let deck = crate::starter::deck(&set.db, list)
                .unwrap_or_else(|e| panic!("deck {name} failed: {e}"));
            assert_eq!(deck.len(), 60, "deck {name} should be 60 cards");
        }
        // The gate itself: an unimplemented FIN card must refuse. Vanille
        // is the stable pick — her meld pairing is deliberately out of
        // scope, so she stays unverified.
        let err = crate::build_deck(&set.db, &[("Vanille, Cheerful l'Cie", 4)]).unwrap_err();
        assert!(err.contains("not verified"), "{err}");
    }

    /// Both FIN decks must play complete games under random legal actions.
    /// This is the same invariant playout the starter set gets: every action
    /// reversible, hash never drifts, game terminates.
    #[test]
    fn fin_decks_survive_random_playouts() {
        let set = fin();
        let c = ConstraintSet::new();

        let mut rng: u64 = 0xF1AF_1AF1;
        let mut next = move |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            (rng % n as u64) as usize
        };

        for seed in 0..8u64 {
            let mut g = game(&set);
            for (p, list) in [(PlayerId::P0, HEROES_GW), (PlayerId::P1, DOMINION_UB)] {
                let mut deck = crate::starter::deck(&set.db, list).unwrap();
                // Cheap shuffle so games differ across seeds.
                for i in (1..deck.len()).rev() {
                    let j = (seed as usize).wrapping_mul(31).wrapping_add(next(i + 1)) % (i + 1);
                    deck.swap(i, j);
                }
                deck.truncate(40);
                for card in deck {
                    g.create_object(card, p, ZoneKey::new(ZoneKind::Library, p), false);
                }
                for _ in 0..7 {
                    mtg_core::rules::draw_card(&mut g, p);
                }
                g.set_life(p, 20);
            }

            let mut decisions = 0;
            while mtg_core::rules::advance_to_decision(&mut g, &c) {
                decisions += 1;
                assert!(decisions < 3000, "game did not terminate");
                let actions = legal_actions(&g, &c);
                assert!(!actions.is_empty(), "decision point with no actions");
                let a = actions[next(actions.len())].clone();
                apply_action(&mut g, &a);
                g.commit_frame();
                g.assert_hash_consistent();
            }
            assert!(g.winner().is_some() || decisions > 0);
        }
    }

    #[test]
    fn suplex_damage_mode_exiles_what_it_kills() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let forayer = put(&mut g, &set, "Qutrub Forayer", PlayerId::P1); // 3/2
        let id = set.db.find_by_name("Suplex").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 0, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(forayer)]))
            .expect("mode 0 should offer the opposing creature")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(
            g.zone_of(forayer),
            ZoneKind::Exile,
            "3 damage kills the 3/2 and the rider exiles it instead of the graveyard"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn suplex_rider_lasts_the_turn_and_artifact_mode_exiles() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1); // 4/4: survives 3
        let id = set.db.find_by_name("Suplex").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 0, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(toad)]))
            .expect("mode 0 at the 4/4")
            .clone();
        apply_action(&mut g, &cast);
        // Resolve directly rather than via resolve_stack: driving the turn
        // machine would pass through cleanup and end the until-EOT rider
        // before the "later the same turn" half of the assertion.
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.on_battlefield(toad), "4/4 survives 3 damage");
        // A death later the same turn is still replaced by exile.
        mtg_core::rules::destroy_permanent(&mut g, toad);
        assert_eq!(g.zone_of(toad), ZoneKind::Exile, "the rider lasts the turn");

        // Mode 1 exiles an artifact.
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P1); // artifact creature
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(giant)]))
            .expect("mode 1 should offer the artifact")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(giant), ZoneKind::Exile, "exile, not destruction");
        g.assert_hash_consistent();
    }

    #[test]
    fn thunder_magic_tiers_gate_on_mana_and_scale_damage() {
        let set = fin();
        let mut g = game(&set);
        // Four mountains: Thunder ({R}) and Thundara ({3}{R}) are affordable,
        // Thundaga ({5}{R}{R}) is not.
        for _ in 0..4 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let id = set.db.find_by_name("Thunder Magic").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let mode_of = |m: u8| {
            actions.iter().any(|a| matches!(a, Action::CastSpell { card, mode, .. }
                if *card == spell && *mode == m))
        };
        assert!(mode_of(0) && mode_of(1), "two affordable tiers");
        assert!(!mode_of(2), "Thundaga needs seven mana");

        let cast = actions
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(giant)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        // Direct resolution: resolve_stack would run to the next decision,
        // crossing cleanup and wearing the damage off before the assert.
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.objects.damage[giant.idx()], 4, "Thundara deals 4");
        assert!(g.on_battlefield(giant));
        // The tier's cost was really paid: all four mountains tapped.
        let untapped = g
            .permanents_of(PlayerId::P0)
            .filter(|&o| !g.has_flag(o, mtg_core::state::ObjFlags::TAPPED))
            .count();
        assert_eq!(untapped, 0, "{{3}}{{R}} consumed all four mountains");
        g.assert_hash_consistent();
    }

    #[test]
    fn phoenix_down_returns_cheap_creature_or_exiles_zombie() {
        let set = fin();
        let mut g = game(&set);
        let down = put(&mut g, &set, "Phoenix Down", PlayerId::P0);
        for _ in 0..2 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let forayer_id = set.db.find_by_name("Qutrub Forayer").unwrap();
        let cheap = g.create_object(
            forayer_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let giant_id = set.db.find_by_name("Iron Giant").unwrap();
        let expensive = g.create_object(
            giant_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let zombie = put(&mut g, &set, "Qutrub Forayer", PlayerId::P1);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        assert!(
            !actions.iter().any(|a| matches!(a, Action::ActivateAbility { targets, .. }
                if targets.as_slice() == [Target::Object(expensive)])),
            "mana value 7 is not returnable"
        );
        assert!(
            actions.iter().any(|a| matches!(a, Action::ActivateAbility { index: 1, targets, .. }
                if targets.as_slice() == [Target::Object(zombie)])),
            "the opposing Zombie is exilable via mode two"
        );
        let activate = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { index: 0, targets, .. }
                if targets.as_slice() == [Target::Object(cheap)]))
            .expect("the mana value 3 creature card is returnable")
            .clone();
        apply_action(&mut g, &activate);
        assert_eq!(g.zone_of(down), ZoneKind::Exile, "exiling itself is a cost, paid now");
        resolve_stack(&mut g);
        assert!(g.on_battlefield(cheap), "returned to the battlefield");
        assert!(g.has_flag(cheap, mtg_core::state::ObjFlags::TAPPED), "enters tapped");
        assert_eq!(g.controller(cheap), PlayerId::P0);
        g.assert_hash_consistent();

        // Mode two: exile the Zombie.
        let mut g = game(&set);
        put(&mut g, &set, "Phoenix Down", PlayerId::P0);
        for _ in 0..2 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let zombie = put(&mut g, &set, "Qutrub Forayer", PlayerId::P1);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let activate = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { index: 1, targets, .. }
                if targets.as_slice() == [Target::Object(zombie)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &activate);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(zombie), ZoneKind::Exile);
        g.assert_hash_consistent();
    }

    #[test]
    fn coliseum_behemoth_mode_is_chosen_as_the_trigger_stacks() {
        let set = fin();
        let mut g = game(&set);
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P1); // artifact
        let behemoth = put(&mut g, &set, "Coliseum Behemoth", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, behemoth);
        settle(&mut g);

        // Even with exactly one artifact, the mode choice must surface:
        // declining the target (drawing) is always the second option.
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let destroy = actions
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(giant)]))
            .expect("destroy mode offered")
            .clone();
        assert!(
            actions.iter().any(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::None])),
            "draw mode offered as declining the target"
        );
        apply_action(&mut g, &destroy);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(giant), ZoneKind::Graveyard, "destroyed, not exiled");

        // Draw mode: same setup, decline the target.
        let mut g = game(&set);
        put(&mut g, &set, "Iron Giant", PlayerId::P1);
        // A library card so the draw is real.
        let mountain = set.db.find_by_name("Mountain").unwrap();
        g.create_object(mountain, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let behemoth = put(&mut g, &set, "Coliseum Behemoth", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, behemoth);
        settle(&mut g);
        let decline = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::None]))
            .unwrap()
            .clone();
        apply_action(&mut g, &decline);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "chose to draw instead");
        g.assert_hash_consistent();
    }

    #[test]
    fn choco_comet_x_scales_with_available_mana() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..4 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1); // 4/4
        let id = set.db.find_by_name("Choco-Comet").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        let with_x = |v: u8| {
            actions.iter().any(|a| matches!(a, Action::CastSpell { card, x, .. }
                if *card == spell && *x == v))
        };
        assert!(with_x(0) && with_x(1) && with_x(2), "X up to two is affordable on four mountains");
        assert!(!with_x(3), "{{X}}{{R}}{{R}} with X=3 needs five mana");

        let cast = actions
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, x: 2, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(toad)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.objects.damage[toad.idx()], 2, "X=2 damage");
        let birds = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Bird")
            .count();
        assert_eq!(birds, 1, "the Bird comes with the comet");
        g.assert_hash_consistent();
    }

    #[test]
    fn syncopate_ransom_is_the_victims_choice() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        // The victim spell: P1's Gigantoad on the stack, with one untapped
        // mountain to pay the ransom with.
        let ransom_land = put(&mut g, &set, "Mountain", PlayerId::P1);
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let victim =
            g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Stack, PlayerId::P1), false);
        let id = set.db.find_by_name("Syncopate").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, x: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(victim)]))
            .expect("Syncopate for X=1 at the stacked spell")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        // Suspended: the ransom is P1's decision.
        let pending = mtg_core::rules::pending_choice(&g).expect("pay-or-lose is a real choice");
        assert_eq!(pending.1, PlayerId::P1);
        let actions = legal_actions(&g, &c);
        let pay = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("paying is offered while the mountain is untapped")
            .clone();
        let decline = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Decline, .. }))
            .unwrap()
            .clone();

        // Branch one: pay. The spell survives and the mountain is tapped.
        apply_action(&mut g, &pay);
        assert_eq!(g.zone_of(victim), ZoneKind::Stack, "paid: not countered");
        assert!(g.has_flag(ransom_land, mtg_core::state::ObjFlags::TAPPED));
        mtg_core::movegen::undo_action(&mut g);

        // Branch two: decline. Countered and exiled, not graveyarded.
        apply_action(&mut g, &decline);
        assert_eq!(g.zone_of(victim), ZoneKind::Exile, "exiled instead of graveyard");
        g.assert_hash_consistent();
    }

    #[test]
    fn cycling_draws_and_landcycling_tutors() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        // Library: a Mountain to find, plus noise.
        let mountain_id = set.db.find_by_name("Mountain").unwrap();
        let forest_id = set.db.find_by_name("Forest").unwrap();
        let lib_mountain = g.create_object(
            mountain_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Library, PlayerId::P0),
            false,
        );
        g.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let crash_id = set.db.find_by_name("Airship Crash").unwrap();
        let crash =
            g.create_object(crash_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let gigas_id = set.db.find_by_name("Hill Gigas").unwrap();
        let gigas =
            g.create_object(gigas_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cycle = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateFromHand { card, .. } if *card == crash))
            .expect("cycling Airship Crash is offered")
            .clone();
        apply_action(&mut g, &cycle);
        assert_eq!(g.zone_of(crash), ZoneKind::Graveyard, "discarded as a cost");
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "cycled into a draw (Gigas + drawn card)");

        // Landcycling: costs are spent, so refill mana first.
        let mut g2 = game(&set);
        for _ in 0..2 {
            put(&mut g2, &set, "Mountain", PlayerId::P0);
        }
        let lib_mountain2 = g2.create_object(
            mountain_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Library, PlayerId::P0),
            false,
        );
        g2.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let gigas2 =
            g2.create_object(gigas_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g2.set_step(mtg_core::ids::Step::PreCombatMain);
        g2.set_priority(PlayerId::P0);
        let cycle = legal_actions(&g2, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateFromHand { card, .. } if *card == gigas2))
            .expect("mountaincycling offered")
            .clone();
        apply_action(&mut g2, &cycle);
        mtg_core::rules::resolve_top(&mut g2);
        let pick = legal_actions(&g2, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == lib_mountain2))
            .expect("the library Mountain is findable")
            .clone();
        apply_action(&mut g2, &pick);
        assert_eq!(g2.zone_of(lib_mountain2), ZoneKind::Hand, "tutored to hand");
        assert_eq!(g2.library(PlayerId::P0).len(), 1, "the Forest stays in the library");
        g2.assert_hash_consistent();
        let _ = (lib_mountain, gigas);
    }

    #[test]
    fn vaynes_treachery_kick_sacrifices_and_deepens() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let fodder = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let id = set.db.find_by_name("Vayne's Treachery").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let kicked = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, cost_object: Some(co), targets, .. }
                if *card == spell && *co == fodder && targets.as_slice() == [Target::Object(victim)]))
            .expect("kicked cast names the sacrifice")
            .clone();
        apply_action(&mut g, &kicked);
        assert_eq!(g.zone_of(fodder), ZoneKind::Graveyard, "kicker cost paid at cast");
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.zone_of(victim), ZoneKind::Graveyard, "-6/-6 kills the 6/6");

        // Without fodder, the kicked mode simply does not exist.
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, mode: 1, .. } if *card == spell)),
            "no artifact or creature to sacrifice: unkickable"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn chocobo_kick_doubles_when_kicked() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..3 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let mine = put(&mut g, &set, "Gigantoad", PlayerId::P1.opponent()); // P0's 4/4
        let theirs = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let id = set.db.find_by_name("Chocobo Kick").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let kicked = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, cost_object: Some(_), targets, .. }
                if *card == spell
                    && targets.as_slice() == [Target::Object(mine), Target::Object(theirs)]))
            .expect("kicked fight offered")
            .clone();
        let Action::CastSpell { cost_object: Some(bounced), .. } = kicked.clone() else {
            unreachable!()
        };
        apply_action(&mut g, &kicked);
        assert_eq!(g.zone_of(bounced), ZoneKind::Hand, "the kicked land is back in hand");
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(
            g.zone_of(theirs),
            ZoneKind::Graveyard,
            "doubled power (8) kills the 6/6"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn malboro_bad_breath_discard_drain_and_exile() {
        let set = fin();
        let mut g = game(&set);
        // P1: two cards in hand, four in library.
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let held =
            g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);
        let swamp_id = set.db.find_by_name("Swamp").unwrap();
        g.create_object(swamp_id, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);
        for _ in 0..4 {
            g.create_object(swamp_id, PlayerId::P1, ZoneKey::new(ZoneKind::Library, PlayerId::P1), false);
        }
        let malboro = put(&mut g, &set, "Malboro", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, malboro);
        settle(&mut g);

        // The discard is P1's pick.
        let c = ConstraintSet::new();
        let life = g.players[PlayerId::P1.idx()].life;
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == held))
            .expect("the opponent chooses their discard")
            .clone();
        apply_action(&mut g, &pick);
        assert_eq!(g.zone_of(held), ZoneKind::Graveyard, "discarded");
        assert_eq!(g.players[PlayerId::P1.idx()].life, life - 2, "lost 2");
        assert_eq!(g.library(PlayerId::P1).len(), 1, "top three exiled");
        // Exile is shared and also parks spent ability objects; count cards.
        let exiled_cards = g
            .zone(ZoneKind::Exile, PlayerId::P1)
            .iter()
            .filter(|&&o| !g.has_flag(o, mtg_core::state::ObjFlags::IS_ABILITY))
            .count();
        assert_eq!(exiled_cards, 3);
        g.assert_hash_consistent();
    }

    #[test]
    fn stun_counters_absorb_untaps_one_at_a_time() {
        let set = fin();
        let mut g = game(&set);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.add_flag(toad, mtg_core::state::ObjFlags::TAPPED);
        g.set_stun_counters(toad, 2);

        mtg_core::rules::untap(&mut g, toad);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "first untap absorbed");
        assert_eq!(g.objects.stun_counters[toad.idx()], 1);
        mtg_core::rules::untap(&mut g, toad);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "second untap absorbed");
        mtg_core::rules::untap(&mut g, toad);
        assert!(!g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "finally untaps");
        // An untap aimed at an already-untapped permanent leaves counters be.
        g.set_stun_counters(toad, 1);
        mtg_core::rules::untap(&mut g, toad);
        assert_eq!(g.objects.stun_counters[toad.idx()], 1, "no untap event, no removal");
        g.assert_hash_consistent();
    }

    #[test]
    fn ice_flan_taps_and_stuns_through_the_full_pipeline() {
        let set = fin();
        let mut g = game(&set);
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let flan = put(&mut g, &set, "Ice Flan", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, flan);
        resolve_stack(&mut g);
        assert!(g.has_flag(giant, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(g.objects.stun_counters[giant.idx()], 1);
        g.assert_hash_consistent();
    }

    #[test]
    fn tonberry_enters_stunned_and_knifes_only_on_your_turn() {
        let set = fin();
        let mut g = game(&set);
        let tonberry = put(&mut g, &set, "Tonberry", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, tonberry);
        assert!(g.has_flag(tonberry, mtg_core::state::ObjFlags::TAPPED), "enters tapped");
        assert_eq!(g.objects.stun_counters[tonberry.idx()], 1, "with a stun counter");

        assert_eq!(g.active, PlayerId::P0);
        let k = mtg_core::rules::derived_keywords(&g, tonberry);
        assert!(k.has(Keywords::FIRST_STRIKE) && k.has(Keywords::DEATHTOUCH), "your turn: armed");
        g.set_active(PlayerId::P1);
        let k = mtg_core::rules::derived_keywords(&g, tonberry);
        assert!(
            !k.has(Keywords::FIRST_STRIKE) && !k.has(Keywords::DEATHTOUCH),
            "opponent's turn: disarmed"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn knights_of_round_ultimate_end_grants_lasting_indestructible() {
        let set = fin();
        let mut g = game(&set);
        let saga = put(&mut g, &set, "Summon: Knights of Round", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let id = set.db.find_by_name("Summon: Knights of Round").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: saga, controller: PlayerId::P0, targets: vec![], x: 5 };
        b.resolve_trigger(&mut g, TriggerKind::Chapter, saga, &ctx);

        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (6, 6), "+2/+2 until end of turn");
        // The buff wears off at cleanup; the keyword counter does not.
        g.clear_eot_effects();
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (4, 4));
        assert!(g.keywords(toad).has(Keywords::INDESTRUCTIBLE), "the counter persists");
        mtg_core::rules::destroy_permanent(&mut g, toad);
        assert!(g.on_battlefield(toad), "indestructible via counter");
        g.assert_hash_consistent();
    }

    #[test]
    fn shiva_stuns_then_diamond_dust_counts_tapped() {
        let set = fin();
        let mut g = game(&set);
        let shiva = put(&mut g, &set, "Summon: Shiva", PlayerId::P0);
        let a = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let b_creature = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let swamp_id = set.db.find_by_name("Swamp").unwrap();
        for _ in 0..3 {
            g.create_object(swamp_id, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        let id = set.db.find_by_name("Summon: Shiva").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();

        let ctx = ResolveCtx {
            source: shiva,
            controller: PlayerId::P0,
            targets: vec![Target::Object(a)],
            x: 1,
        };
        b.resolve_trigger(&mut g, TriggerKind::Chapter, shiva, &ctx);
        assert!(g.has_flag(a, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(g.objects.stun_counters[a.idx()], 1);

        g.add_flag(b_creature, mtg_core::state::ObjFlags::TAPPED);
        let ctx = ResolveCtx { source: shiva, controller: PlayerId::P0, targets: vec![], x: 3 };
        b.resolve_trigger(&mut g, TriggerKind::Chapter, shiva, &ctx);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "two tapped opposing creatures, two draws");
        g.assert_hash_consistent();
    }

    #[test]
    fn rosa_triggers_at_the_beginning_of_your_combat() {
        let set = fin();
        let mut g = game(&set);
        let rosa = put(&mut g, &set, "Rosa, Resolute White Mage", PlayerId::P0);
        // A library card so turn machinery never draws from empty.
        let swamp_id = set.db.find_by_name("Swamp").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..3 {
                g.create_object(swamp_id, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        settle(&mut g);
        // The next decision after an empty main is declaring attackers, by
        // which point the begin-of-combat trigger has resolved on Rosa
        // herself (the only legal target, auto-chosen).
        assert_eq!(g.step, mtg_core::ids::Step::DeclareAttackers);
        assert_eq!(g.objects.plus_counters[rosa.idx()], 1, "counter from the trigger");
        assert!(
            mtg_core::rules::derived_keywords(&g, rosa).has(Keywords::LIFELINK),
            "lifelink until end of turn"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn omega_wave_cannon_scales_with_nonbasic_lands() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Treno, Dark City", PlayerId::P0); // nonbasic (Town)
        put(&mut g, &set, "Swamp", PlayerId::P0); // basic: does not count
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let omega = put(&mut g, &set, "Omega, Heartless Evolution", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, omega);
        settle(&mut g);

        let c = ConstraintSet::new();
        let life = g.players[PlayerId::P0.idx()].life;
        let choose = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(giant)]))
            .expect("the up-to-one target is a real choice")
            .clone();
        apply_action(&mut g, &choose);
        resolve_stack(&mut g);
        assert!(g.has_flag(giant, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(g.objects.stun_counters[giant.idx()], 1, "one nonbasic land");
        assert_eq!(g.players[PlayerId::P0.idx()].life, life + 1, "gain X");
        g.assert_hash_consistent();
    }

    #[test]
    fn ultros_two_triggers_gate_on_mana_spent() {
        let set = fin();

        // Below both thresholds: neither trigger exists (CR 603.4).
        let mut g = game(&set);
        let ultros = put(&mut g, &set, "Ultros, Obnoxious Octopus", PlayerId::P0);
        put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let queued =
            mtg_core::rules::queue_trigger(&mut g, ultros, TriggerKind::CastNoncreature, Some(3));
        assert!(queued.is_empty(), "three mana: no trigger at all");

        // Between the thresholds: only the tap-and-stun instance.
        let queued =
            mtg_core::rules::queue_trigger(&mut g, ultros, TriggerKind::CastNoncreature, Some(6));
        assert_eq!(queued.len(), 1, "six mana: the four-mana trigger only");
        resolve_stack(&mut g);

        // Past both: both instances, resolving to tap+stun and eight counters.
        let mut g = game(&set);
        let ultros = put(&mut g, &set, "Ultros, Obnoxious Octopus", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let queued =
            mtg_core::rules::queue_trigger(&mut g, ultros, TriggerKind::CastNoncreature, Some(9));
        assert_eq!(queued.len(), 2, "nine mana: both triggers");
        resolve_stack(&mut g);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(g.objects.stun_counters[toad.idx()], 1);
        assert_eq!(g.objects.plus_counters[ultros.idx()], 8, "the eight-mana body blow");
        g.assert_hash_consistent();
    }

    #[test]
    fn capital_city_sells_any_color_for_one() {
        let set = fin();
        let card = set.db.get(set.db.find_by_name("Capital City").unwrap());
        assert!(card.verified);
        assert!(card.produces_colorless, "the {{T}}: Add {{C}} half is data");

        let mut g = game(&set);
        let city = put(&mut g, &set, "Capital City", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        // Index 1 is Blue in the spec order (W, U, B, R, G).
        let buy_blue = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, index: 1, .. } if *source == city))
            .expect("the costed any-color ability is offered")
            .clone();
        apply_action(&mut g, &buy_blue);
        assert_eq!(
            g.players[PlayerId::P0.idx()].pool.colored[Color::Blue as usize],
            1,
            "mana in the pool immediately, no stack object"
        );
        assert!(g.stack().is_empty(), "mana abilities do not use the stack");
        assert!(g.has_flag(city, mtg_core::state::ObjFlags::TAPPED));
        g.assert_hash_consistent();
    }

    #[test]
    fn cid_counts_artificers_in_play_and_graveyard() {
        let set = fin();
        let mut g = game(&set);
        let cid = put(&mut g, &set, "Cid, Timeless Artificer", PlayerId::P0);
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P0); // artifact creature
        let hero_id = set.db.find_by_name("Hero").unwrap();
        let hero = g.create_object(
            hero_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            true,
        );
        // An Artificer card in the graveyard counts too.
        let salvagers = set.db.find_by_name("Al Bhed Salvagers").unwrap();
        g.create_object(salvagers, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);

        // Cid on the field + Salvagers in the graveyard = 2.
        assert_eq!(mtg_core::rules::derived_pt(&g, giant), (8, 8), "6/6 + 2");
        assert_eq!(mtg_core::rules::derived_pt(&g, hero), (3, 3), "1/1 Hero + 2");
        assert_eq!(mtg_core::rules::derived_pt(&g, cid), (4, 4), "Cid is neither");
        g.assert_hash_consistent();
    }

    #[test]
    fn crew_animates_a_vehicle_for_the_turn() {
        let set = fin();
        let mut g = game(&set);
        let armor = put(&mut g, &set, "Magitek Armor", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        // Uncrewed: an artifact, not a creature — cannot attack, not a
        // creature target.
        assert!(!g.is_creature(armor));
        assert!(!mtg_core::rules::can_attack(&g, armor));

        let c = ConstraintSet::new();
        let crew = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::Crew { vehicle, crew } if *vehicle == armor && crew.as_slice() == [toad]))
            .expect("crewing with the 4/4 is offered")
            .clone();
        apply_action(&mut g, &crew);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "crew tapped as cost");
        assert!(!g.is_creature(armor), "not yet: the crew ability is on the stack");
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.is_creature(armor), "animated");
        assert_eq!(mtg_core::rules::derived_pt(&g, armor), (4, 4));
        assert!(mtg_core::rules::can_attack(&g, armor));

        // The animation is until end of turn.
        g.clear_eot_effects();
        assert!(!g.is_creature(armor), "back to being a hunk of magitek");
        g.assert_hash_consistent();
    }

    #[test]
    fn crew_two_takes_a_pair_of_small_creatures() {
        let set = fin();
        let mut g = game(&set);
        let ship = put(&mut g, &set, "Adventurer's Airship", PlayerId::P0);
        let hero_id = set.db.find_by_name("Hero").unwrap();
        let h1 = g.create_object(hero_id, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), true);
        let h2 = g.create_object(hero_id, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), true);
        g.clear_flag(h1, mtg_core::state::ObjFlags::SUMMONING_SICK);
        g.clear_flag(h2, mtg_core::state::ObjFlags::SUMMONING_SICK);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        assert!(
            !actions.iter().any(|a| matches!(a, Action::Crew { crew, .. } if crew.len() == 1)),
            "no single 1/1 can crew 2"
        );
        let crew = actions
            .iter()
            .find(|a| matches!(a, Action::Crew { vehicle, crew } if *vehicle == ship && crew.len() == 2))
            .expect("two Heroes together crew it")
            .clone();
        apply_action(&mut g, &crew);
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.is_creature(ship));
        g.assert_hash_consistent();
    }

    #[test]
    fn prima_vista_animates_itself_off_a_big_spell() {
        let set = fin();
        let mut g = game(&set);
        let ship = put(&mut g, &set, "The Prima Vista", PlayerId::P0);
        assert!(
            mtg_core::rules::queue_trigger(&mut g, ship, TriggerKind::CastNoncreature, Some(3))
                .is_empty(),
            "three mana: the trigger does not exist"
        );
        mtg_core::rules::queue_trigger(&mut g, ship, TriggerKind::CastNoncreature, Some(5));
        resolve_stack(&mut g);
        assert!(g.is_creature(ship), "the opera house takes the stage");
        g.assert_hash_consistent();
    }

    #[test]
    fn phantom_train_eats_a_body_and_becomes_a_spirit() {
        let set = fin();
        let mut g = game(&set);
        let train = put(&mut g, &set, "Phantom Train", PlayerId::P0);
        let fodder = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let act = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, sacrifice, .. }
                if *source == train && sacrifice.as_slice() == [fodder]))
            .expect("the sacrifice activation is offered")
            .clone();
        apply_action(&mut g, &act);
        assert!(!g.on_battlefield(fodder), "cost paid on activation");
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.is_creature(train));
        assert_eq!(g.objects.plus_counters[train.idx()], 1);
        assert!(has_subtype(&g, train, "Spirit"), "a Spirit while animated");
        assert_eq!(mtg_core::rules::derived_pt(&g, train), (5, 5), "4/4 + counter");

        g.clear_eot_effects();
        assert!(!has_subtype(&g, train, "Spirit"), "the haunting ends at cleanup");
        assert_eq!(g.objects.plus_counters[train.idx()], 1, "the counter does not");
        g.assert_hash_consistent();
    }

    #[test]
    fn seed_academy_transforms_at_a_town_discount() {
        let set = fin();
        let mut g = game(&set);
        let academy = put(&mut g, &set, "Balamb Garden, SeeD Academy", PlayerId::P0);
        put(&mut g, &set, "Treno, Dark City", PlayerId::P0);
        put(&mut g, &set, "Treno, Dark City", PlayerId::P0);
        // Full price {5}{G}{U}; two other Towns bring it to {3}{G}{U}.
        let id = set.db.find_by_name("Balamb Garden, SeeD Academy").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        assert_eq!(b.abilities(&g, academy)[0].mana.generic, 3);

        for _ in 0..2 {
            put(&mut g, &set, "Forest", PlayerId::P0);
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        put(&mut g, &set, "Swamp", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let act = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == academy))
            .expect("the transform activation is affordable")
            .clone();
        apply_action(&mut g, &act);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.card(academy).name, "Balamb Garden, Airborne", "transformed");
        assert!(g.has_flag(academy, mtg_core::state::ObjFlags::TAPPED), "the {{T}} cost holds");
        assert!(!g.is_creature(academy), "a Vehicle, not yet crewed");
        g.assert_hash_consistent();
    }

    #[test]
    fn sidequest_card_collection_loots_then_transforms() {
        let set = fin();
        let mut g = game(&set);
        let swamp_id = set.db.find_by_name("Swamp").unwrap();
        for _ in 0..5 {
            g.create_object(swamp_id, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        let quest = put(&mut g, &set, "Sidequest: Card Collection", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, quest);
        settle(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 3, "drew three");

        // Two discards, each a real pick.
        let c = ConstraintSet::new();
        for expected_hand in [2usize, 1] {
            let pick = legal_actions(&g, &c)
                .iter()
                .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
                .expect("a discard pick")
                .clone();
            apply_action(&mut g, &pick);
            settle(&mut g);
            assert_eq!(g.hand(PlayerId::P0).len(), expected_hand);
        }

        // End step with eight or more cards in the graveyard: transform.
        for _ in 0..6 {
            g.create_object(swamp_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        }
        let id = set.db.find_by_name("Sidequest: Card Collection").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: quest, controller: PlayerId::P0, targets: vec![], x: 0 };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::EndStep, quest, &ctx);
        assert!(matches!(r, Resolution::Done));
        assert_eq!(g.card(quest).name, "Magicked Card");
        g.assert_hash_consistent();
    }

    #[test]
    fn aerith_taps_three_and_stuns_a_chosen_one() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..4 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let a = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let b = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let c_ = put(&mut g, &set, "Qutrub Forayer", PlayerId::P1);
        let id = set.db.find_by_name("Aerith Rescue Mission").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a2| matches!(a2, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell
                    && targets.iter().filter(|t| t.object().is_some()).count() == 3))
            .expect("all three targets fillable")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        for o in [a, b, c_] {
            assert!(g.has_flag(o, mtg_core::state::ObjFlags::TAPPED), "all three tapped");
        }
        // The stun recipient is a real pick among the three.
        let picks = legal_actions(&g, &c);
        assert!(picks.iter().all(|p| matches!(p, Action::MakeChoice { .. })));
        let pick = picks
            .iter()
            .find(|p| matches!(p, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == b))
            .unwrap()
            .clone();
        apply_action(&mut g, &pick);
        assert_eq!(g.objects.stun_counters[b.idx()], 1);
        assert_eq!(g.objects.stun_counters[a.idx()], 0);
        g.assert_hash_consistent();
    }

    #[test]
    fn fight_on_returns_up_to_two_creature_cards() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let c1 = g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        let c2 = g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        // A non-creature card that must never be offered.
        let crash_id = set.db.find_by_name("Airship Crash").unwrap();
        let junk = g.create_object(crash_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        let id = set.db.find_by_name("Fight On!").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        assert!(
            !actions.iter().any(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.contains(&Target::Object(junk)))),
            "the instant in the graveyard is not a creature card"
        );
        let cast = actions
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell
                    && targets.iter().filter(|t| t.object().is_some()).count() == 2))
            .expect("both creature cards at once")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.zone_of(c1), ZoneKind::Hand);
        assert_eq!(g.zone_of(c2), ZoneKind::Hand);
        g.assert_hash_consistent();
    }

    #[test]
    fn crystals_discount_their_color_and_double_their_thing() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "The Wind Crystal", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        // Aerith Rescue Mission is {3}{W}: four mana at full price, three
        // with the crystal's discount.
        let id = set.db.find_by_name("Aerith Rescue Mission").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        assert!(
            legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell)),
            "three mana suffices with the discount"
        );

        // Doubled life gain, seen through the one gain funnel.
        let before = g.players[PlayerId::P0.idx()].life;
        mtg_core::rules::gain_life(&mut g, PlayerId::P0, 3);
        assert_eq!(g.players[PlayerId::P0.idx()].life, before + 6);
        // The opponent's gains are their own business.
        let before = g.players[PlayerId::P1.idx()].life;
        mtg_core::rules::gain_life(&mut g, PlayerId::P1, 3);
        assert_eq!(g.players[PlayerId::P1.idx()].life, before + 3);
        g.assert_hash_consistent();
    }

    #[test]
    fn earth_crystal_doubles_counters_and_distributes() {
        let set = fin();
        let mut g = game(&set);
        let crystal = put(&mut g, &set, "The Earth Crystal", PlayerId::P0);
        let a = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let b = put(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        let theirs = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        for _ in 0..6 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        // The split mode exists with two distinct targets (checked before
        // activating anything: the tap cost removes both modes).
        assert!(actions.iter().any(
            |x| matches!(x, Action::ActivateAbility { source, index: 1, targets, .. }
                if *source == crystal
                    && targets.as_slice() == [Target::Object(a), Target::Object(b)])
        ));

        // "Both on one" mode, doubled by the crystal itself: 2 -> 4.
        let act = actions
            .iter()
            .find(|x| matches!(x, Action::ActivateAbility { source, index: 0, targets, .. }
                if *source == crystal && targets.as_slice() == [Target::Object(a)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &act);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.objects.plus_counters[a.idx()], 4, "two counters, doubled");

        // Counters on the opponent's creatures are not doubled.
        mtg_core::rules::put_plus_counters(&mut g, theirs, 1);
        assert_eq!(g.objects.plus_counters[theirs.idx()], 1);
        g.assert_hash_consistent();
    }

    #[test]
    fn water_crystal_taxes_opposing_mills() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "The Water Crystal", PlayerId::P0);
        let swamp = set.db.find_by_name("Swamp").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(swamp, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        mtg_core::rules::mill_cards(&mut g, PlayerId::P1, 2);
        assert_eq!(g.library(PlayerId::P1).len(), 2, "two plus four milled");
        mtg_core::rules::mill_cards(&mut g, PlayerId::P0, 2);
        assert_eq!(g.library(PlayerId::P0).len(), 6, "your own mills untouched");
        g.assert_hash_consistent();
    }

    #[test]
    fn diamond_weapon_costs_less_and_shrugs_combat_damage() {
        let set = fin();
        let mut g = game(&set);
        let swamp = set.db.find_by_name("Swamp").unwrap();
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        for _ in 0..3 {
            g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        }
        g.create_object(swamp, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        let id = set.db.find_by_name("Diamond Weapon").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        // Four permanent cards in the graveyard: {7}{G}{G} -> {3}{G}{G}.
        let eff = mtg_core::rules::effective_cast_cost(&g, PlayerId::P0, spell, set.db.get(id).mana_cost);
        assert_eq!(eff.generic, 3);

        // Immune: a blocker deals it nothing.
        let dw = put(&mut g, &set, "Diamond Weapon", PlayerId::P0);
        let blocker = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        g.add_flag(dw, mtg_core::state::ObjFlags::ATTACKING);
        g.add_flag(dw, mtg_core::state::ObjFlags::WAS_BLOCKED);
        g.add_flag(blocker, mtg_core::state::ObjFlags::BLOCKING);
        g.set_attached_to(blocker, dw);
        mtg_core::rules::combat_damage(&mut g, false);
        assert_eq!(g.objects.damage[dw.idx()], 0, "prevented");
        assert!(g.objects.damage[blocker.idx()] > 0, "its own damage still lands");
        g.assert_hash_consistent();
    }

    #[test]
    fn fate_of_the_sun_cryst_prices_by_target() {
        let set = fin();
        let mut g = game(&set);
        let tapped = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.add_flag(tapped, mtg_core::state::ObjFlags::TAPPED);
        let untapped = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        for _ in 0..3 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let id = set.db.find_by_name("Fate of the Sun-Cryst").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        // Three mana: only the discounted mode, only at the tapped creature.
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        assert!(actions.iter().any(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
            if *card == spell && targets.as_slice() == [Target::Object(tapped)])));
        assert!(
            !actions.iter().any(|a| matches!(a, Action::CastSpell { card, mode: 0, .. } if *card == spell)),
            "full price needs five mana"
        );
        assert!(
            !actions.iter().any(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(untapped)])),
            "the discount cannot aim at an untapped creature"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn bartz_affinity_counts_birds_and_the_flock_pecks() {
        let set = fin();
        let mut g = game(&set);
        let bird_id = set.db.find_by_name("Bird").unwrap();
        for _ in 0..2 {
            let b = g.create_object(bird_id, PlayerId::P0, ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0), true);
            g.clear_flag(b, mtg_core::state::ObjFlags::SUMMONING_SICK);
        }
        let id = set.db.find_by_name("Bartz and Boko").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        // {3}{G}{G} with two Birds out: {1}{G}{G}.
        let eff = mtg_core::rules::effective_cast_cost(&g, PlayerId::P0, spell, set.db.get(id).mana_cost);
        assert_eq!(eff.generic, 1);

        let bartz = put(&mut g, &set, "Bartz and Boko", PlayerId::P0);
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1);
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        b.resolve_trigger(
            &mut g,
            TriggerKind::EntersBattlefield,
            bartz,
            &ResolveCtx {
                source: bartz,
                controller: PlayerId::P0,
                targets: vec![Target::Object(victim)],
                x: 0,
            },
        );
        assert_eq!(g.objects.damage[victim.idx()], 4, "two 2/2 Birds peck for four");
        g.assert_hash_consistent();
    }

    #[test]
    fn fire_crystal_copy_lives_fast_and_dies_at_end_step() {
        let set = fin();
        let mut g = game(&set);
        let crystal = put(&mut g, &set, "The Fire Crystal", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        for _ in 0..6 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        // Libraries so draws never end the game mid-test.
        let m = set.db.find_by_name("Mountain").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                g.create_object(m, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        // Team haste from the crystal.
        assert!(mtg_core::rules::derived_keywords(&g, toad).has(Keywords::HASTE));
        // Red discount: Suplex {1}{R} becomes {R}.
        let suplex = set.db.find_by_name("Suplex").unwrap();
        let spell = g.create_object(suplex, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let eff = mtg_core::rules::effective_cast_cost(&g, PlayerId::P0, spell, set.db.get(suplex).mana_cost);
        assert_eq!(eff.generic, 0);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let act = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == crystal && targets.as_slice() == [Target::Object(toad)]))
            .expect("the copy ability is offered")
            .clone();
        apply_action(&mut g, &act);
        mtg_core::rules::resolve_top(&mut g);

        let token = g
            .permanents_of(PlayerId::P0)
            .find(|&o| o != toad && set.db.get(g.objects.card[o.idx()]).name == "Gigantoad")
            .expect("the copy exists");
        assert!(g.has_flag(token, mtg_core::state::ObjFlags::TOKEN));
        assert!(
            mtg_core::rules::can_attack(&g, token),
            "sick but hasty: it can attack right away"
        );

        // Drive the turn to its end: the delayed trigger sacrifices the copy.
        for _ in 0..200 {
            if !g.on_battlefield(token) || g.turn > 1 {
                break;
            }
            if !mtg_core::rules::advance_to_decision(&mut g, &c) {
                break;
            }
            let actions = legal_actions(&g, &c);
            let a = actions
                .iter()
                .find(|a| matches!(a, Action::PassPriority))
                .unwrap_or(&actions[0])
                .clone();
            apply_action(&mut g, &a);
            g.commit_frame();
        }
        assert!(!g.on_battlefield(token), "sacrificed at the end step");
        assert!(g.on_battlefield(toad), "the original is untouched");
        g.assert_hash_consistent();
    }

    #[test]
    fn darkness_crystal_takes_what_would_die() {
        let set = fin();
        let mut g = game(&set);
        let crystal = put(&mut g, &set, "The Darkness Crystal", PlayerId::P0);
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let own = put(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        let life = g.players[PlayerId::P0.idx()].life;

        mtg_core::rules::destroy_permanent(&mut g, victim);
        assert_eq!(g.zone_of(victim), ZoneKind::Exile, "taken, not dead");
        assert_eq!(g.objects.attached_to[victim.idx()], crystal, "tracked");
        assert_eq!(g.players[PlayerId::P0.idx()].life, life + 2);

        // Your own creatures still just die.
        mtg_core::rules::destroy_permanent(&mut g, own);
        assert_eq!(g.zone_of(own), ZoneKind::Graveyard);

        // The recovery ability targets exactly the tracked card.
        for _ in 0..6 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let act = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == crystal && targets.as_slice() == [Target::Object(victim)]))
            .expect("the taken creature is recoverable")
            .clone();
        apply_action(&mut g, &act);
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.on_battlefield(victim));
        assert_eq!(g.controller(victim), PlayerId::P0, "under your control");
        assert!(g.has_flag(victim, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(g.objects.plus_counters[victim.idx()], 2, "two counters");
        g.assert_hash_consistent();
    }

    #[test]
    fn valkyrie_surveils_two_with_exact_picks() {
        let set = fin();
        // Path one: yard both.
        let mut g = game(&set);
        let m = set.db.find_by_name("Mountain").unwrap();
        let f = set.db.find_by_name("Forest").unwrap();
        g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false); // bottom
        let b_card = g.create_object(f, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let a_card = g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false); // top
        let valk = put(&mut g, &set, "Valkyrie Aerial Unit", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, valk);
        settle(&mut g);

        let c = ConstraintSet::new();
        let yard = |g: &Game, c: &ConstraintSet| {
            legal_actions(g, c)
                .iter()
                .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
                .unwrap()
                .clone()
        };
        let a1 = yard(&g, &c);
        apply_action(&mut g, &a1); // A to the yard
        settle(&mut g);
        let a2 = yard(&g, &c);
        apply_action(&mut g, &a2); // B to the yard
        assert_eq!(g.zone_of(a_card), ZoneKind::Graveyard);
        assert_eq!(g.zone_of(b_card), ZoneKind::Graveyard);
        assert_eq!(g.library(PlayerId::P0).len(), 1);
        g.assert_hash_consistent();

        // Path two: keep both, swapped — B ends up on top.
        let mut g = game(&set);
        g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let b2 = g.create_object(f, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        let valk = put(&mut g, &set, "Valkyrie Aerial Unit", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, valk);
        settle(&mut g);
        let keep = |g: &Game, c: &ConstraintSet| {
            legal_actions(g, c)
                .iter()
                .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
                .unwrap()
                .clone()
        };
        let k1 = keep(&g, &c);
        apply_action(&mut g, &k1); // keep A
        settle(&mut g);
        let k2 = keep(&g, &c);
        apply_action(&mut g, &k2); // keep B
        settle(&mut g);
        let sw = yard(&g, &c);
        apply_action(&mut g, &sw); // Index(1) at the order stage = swap
        assert_eq!(*g.library(PlayerId::P0).last().unwrap(), b2, "B surfaced on top");
        g.assert_hash_consistent();

        // Affinity: two artifacts shave {2}.
        let mut g = game(&set);
        put(&mut g, &set, "Phoenix Down", PlayerId::P0);
        put(&mut g, &set, "Iron Giant", PlayerId::P0);
        let id = set.db.find_by_name("Valkyrie Aerial Unit").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let eff = mtg_core::rules::effective_cast_cost(&g, PlayerId::P0, spell, set.db.get(id).mana_cost);
        assert_eq!(eff.generic, 3, "{{5}} minus two artifacts");
    }

    #[test]
    fn ffi_spell_school_modal_batch() {
        let set = fin();

        // Fire Magic: Fira sweeps for 2.
        let mut g = game(&set);
        for _ in 0..3 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let small = put(&mut g, &set, "Qutrub Forayer", PlayerId::P1); // 3/2
        let big = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let id = set.db.find_by_name("Fire Magic").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, .. } if *card == spell))
            .expect("Fira affordable on three mountains")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.zone_of(small), ZoneKind::Graveyard, "the 3/2 burns");
        assert_eq!(g.objects.damage[big.idx()], 2, "the 6/6 is singed");

        // Tifa's Limit Break: Meteor Strikes doubles a counter-grown creature.
        let mut g = game(&set);
        for _ in 0..3 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0); // 4/4
        g.add_plus_counters(toad, 1); // 5/5
        let id = set.db.find_by_name("Tifa's Limit Break").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(toad)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (10, 10), "5/5 doubled");

        // Battle Menu: Magic mode only offers power-4+ targets.
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let weenie = put(&mut g, &set, "Qutrub Forayer", PlayerId::P1); // 3/2
        let giant = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let id = set.db.find_by_name("Battle Menu").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let actions = legal_actions(&g, &c);
        assert!(actions.iter().any(|a| matches!(a, Action::CastSpell { card, mode: 2, targets, .. }
            if *card == spell && targets.as_slice() == [Target::Object(giant)])));
        assert!(!actions.iter().any(|a| matches!(a, Action::CastSpell { card, mode: 2, targets, .. }
            if *card == spell && targets.as_slice() == [Target::Object(weenie)])));
        // Ability mode may still buff the weenie.
        assert!(actions.iter().any(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
            if *card == spell && targets.as_slice() == [Target::Object(weenie)])));
    }

    #[test]
    fn ice_magic_blizzara_owner_picks_top_or_bottom() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..4 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        // P1's library has two known cards; the toad will go under both.
        let m = set.db.find_by_name("Mountain").unwrap();
        for _ in 0..2 {
            g.create_object(m, PlayerId::P1, ZoneKey::new(ZoneKind::Library, PlayerId::P1), false);
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let id = set.db.find_by_name("Ice Magic").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(toad)]))
            .expect("Blizzara affordable")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        // The pick belongs to the creature's owner, P1.
        let pending = mtg_core::rules::pending_choice(&g).unwrap();
        assert_eq!(pending.1, PlayerId::P1);
        let bottom = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .unwrap()
            .clone();
        apply_action(&mut g, &bottom);
        assert_eq!(g.zone_of(toad), ZoneKind::Library);
        assert_eq!(g.library(PlayerId::P1)[0], toad, "bottom of the library");
        assert_eq!(g.library(PlayerId::P1).len(), 3);
        g.assert_hash_consistent();
    }

    #[test]
    fn poison_the_waters_rips_the_casters_pick() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let held = g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);
        let swamp_id = set.db.find_by_name("Swamp").unwrap();
        let land_in_hand =
            g.create_object(swamp_id, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);
        let id = set.db.find_by_name("Poison the Waters").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Player(PlayerId::P1)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        // The caster picks; only the creature card is pickable.
        let pending = mtg_core::rules::pending_choice(&g).unwrap();
        assert_eq!(pending.1, PlayerId::P0, "'you choose' means the caster");
        let actions = legal_actions(&g, &c);
        assert!(!actions.iter().any(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == land_in_hand)));
        let pick = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == held))
            .unwrap()
            .clone();
        apply_action(&mut g, &pick);
        assert_eq!(g.zone_of(held), ZoneKind::Graveyard, "ripped");
        g.assert_hash_consistent();
    }

    #[test]
    fn flashback_casts_from_the_grave_and_exiles_after() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..7 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let id = set.db.find_by_name("Gysahl Greens").unwrap();
        let dead =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == dead))
            .expect("flashback offered from the graveyard")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        let birds = g
            .permanents_of(PlayerId::P0)
            .filter(|o| set.db.get(g.objects.card[o.idx()]).name == "Bird")
            .count();
        assert_eq!(birds, 1);
        assert_eq!(g.zone_of(dead), ZoneKind::Exile, "flashback exiles on the way out");
        assert!(
            g.has_flag(dead, mtg_core::state::ObjFlags::FLASHBACK),
            "and the mark stays, for Sorceress's Schemes"
        );

        // Recovery: Sorceress's Schemes mode two pulls it back to hand.
        for _ in 0..5 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let ss = set.db.find_by_name("Sorceress's Schemes").unwrap();
        let spell = g.create_object(ss, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let recover = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(dead)]))
            .expect("the exiled flashback card is recoverable")
            .clone();
        apply_action(&mut g, &recover);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.zone_of(dead), ZoneKind::Hand);
        assert!(
            !g.has_flag(dead, mtg_core::state::ObjFlags::FLASHBACK),
            "back in hand it is just a card"
        );
        assert_eq!(
            g.players[PlayerId::P0.idx()].pool.colored[Color::Red as usize],
            1,
            "and it paid back {{R}}"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn laughing_mad_charges_a_discard_either_way() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..4 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let m = set.db.find_by_name("Mountain").unwrap();
        for _ in 0..4 {
            g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        let fodder = g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let id = set.db.find_by_name("Laughing Mad").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, cost_object: Some(co), .. }
                if *card == spell && *co == fodder))
            .expect("the additional discard is part of the cast")
            .clone();
        apply_action(&mut g, &cast);
        assert_eq!(g.zone_of(fodder), ZoneKind::Graveyard, "paid on casting");
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "drew two");

        // With an empty hand besides itself, the graveyard cast cannot pay
        // the additional cost — flashback does not waive it (CR 702.34c).
        let mut g2 = game(&set);
        for _ in 0..5 {
            put(&mut g2, &set, "Mountain", PlayerId::P0);
        }
        let dead = g2.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        g2.set_step(mtg_core::ids::Step::PreCombatMain);
        g2.set_priority(PlayerId::P0);
        assert!(
            !legal_actions(&g2, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, .. } if *card == dead)),
            "no card to discard: unpayable"
        );
        g2.assert_hash_consistent();
    }

    #[test]
    fn random_encounter_troops_report_back_at_end_step() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..6 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        // An all-creature library: whatever the hash-seeded order picks,
        // the mill finds troops (the exact hash shifts as engine state
        // grows, so a mixed library would make this test brittle).
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let m = set.db.find_by_name("Mountain").unwrap();
        for _ in 0..7 {
            g.create_object(
                toad_id,
                PlayerId::P0,
                ZoneKey::new(ZoneKind::Library, PlayerId::P0),
                false,
            );
        }
        for _ in 0..3 {
            g.create_object(m, PlayerId::P1, ZoneKey::new(ZoneKind::Library, PlayerId::P1), false);
        }
        let id = set.db.find_by_name("Random Encounter").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        let troops: Vec<ObjId> = g
            .creatures_of(PlayerId::P0)
            .filter(|&o| g.has_flag(o, mtg_core::state::ObjFlags::RETURN_AT_END_STEP))
            .collect();
        assert!(!troops.is_empty(), "some creatures were milled into service");
        for &t in &troops {
            assert!(mtg_core::rules::can_attack(&g, t), "hasty");
        }

        // Drive to end of turn: they return to hand.
        for _ in 0..200 {
            if troops.iter().all(|&t| !g.on_battlefield(t)) || g.turn > 1 {
                break;
            }
            if !mtg_core::rules::advance_to_decision(&mut g, &c) {
                break;
            }
            let actions = legal_actions(&g, &c);
            let a = actions
                .iter()
                .find(|a| matches!(a, Action::PassPriority))
                .unwrap_or(&actions[0])
                .clone();
            apply_action(&mut g, &a);
            g.commit_frame();
        }
        for &t in &troops {
            assert_eq!(g.zone_of(t), ZoneKind::Hand, "reported back at end step");
        }
        g.assert_hash_consistent();
    }

    #[test]
    fn aettir_sets_base_pt_to_life_total() {
        let set = fin();
        let mut g = game(&set);
        let sword = put(&mut g, &set, "Aettir and Priwen", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0); // 4/4
        g.set_attached_to(sword, toad);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (20, 20), "life total");
        mtg_core::rules::lose_life(&mut g, PlayerId::P0, 5);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (15, 15), "tracks life");
        mtg_core::rules::put_plus_counters(&mut g, toad, 1);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (16, 16), "counters on top");
        g.assert_hash_consistent();
    }

    #[test]
    fn cloud_midgar_doubles_his_own_gear_triggers() {
        let set = fin();
        let mut g = game(&set);
        let cloud = put(&mut g, &set, "Cloud, Midgar Mercenary", PlayerId::P0);
        // Ultima Weapon has an attack trigger; attach it to Cloud.
        let weapon = put(&mut g, &set, "Ultima Weapon", PlayerId::P0);
        g.set_attached_to(weapon, cloud);

        // Equipped: the weapon's attack trigger queues twice.
        let queued = mtg_core::rules::queue_trigger(&mut g, weapon, TriggerKind::Attacks, None);
        assert_eq!(queued.len(), 2, "triggers an additional time");

        // Unequipped: once.
        g.set_attached_to(weapon, mtg_core::ids::ObjId::NONE);
        let queued = mtg_core::rules::queue_trigger(&mut g, weapon, TriggerKind::Attacks, None);
        assert_eq!(queued.len(), 1, "no doubling while unarmed");
        g.assert_hash_consistent();
    }

    #[test]
    fn item_shopkeep_targets_only_attacking_equipped() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Item Shopkeep", PlayerId::P0);
        let armed = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let sword = put(&mut g, &set, "Aettir and Priwen", PlayerId::P0);
        g.set_attached_to(sword, armed);
        let bare = put(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let attack = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::DeclareAttackers(v)
                if v.contains(&armed) && v.contains(&bare) && v.len() == 2))
            .expect("attack with the armed and bare creatures")
            .clone();
        apply_action(&mut g, &attack);
        settle(&mut g);

        // The shopkeep's trigger auto-picked the only legal target: the
        // armed attacker (the bare one is not equipped).
        resolve_stack(&mut g);
        assert!(
            mtg_core::rules::derived_keywords(&g, armed).has(Keywords::MENACE),
            "the armed attacker gained menace"
        );
        assert!(!mtg_core::rules::derived_keywords(&g, bare).has(Keywords::MENACE));
        g.assert_hash_consistent();
    }

    #[test]
    fn light_of_judgment_burns_then_smashes_gear() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..5 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let victim = put(&mut g, &set, "Iron Giant", PlayerId::P1); // 6/6
        let sword = put(&mut g, &set, "Aettir and Priwen", PlayerId::P1);
        g.set_attached_to(sword, victim);
        let id = set.db.find_by_name("Light of Judgment").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(victim)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        // Damage applied; now the optional gear-smash pick.
        let smash = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == sword))
            .expect("the attached sword is smashable")
            .clone();
        apply_action(&mut g, &smash);
        assert_eq!(g.zone_of(sword), ZoneKind::Graveyard);
        // 20-life Aettir made the giant 20/20; 6 damage did not kill it, and
        // losing the sword afterwards drops it back to 6/6 with 6 damage —
        // dead to state-based actions the moment they run.
        mtg_core::rules::state_based_actions(&mut g);
        assert_eq!(g.zone_of(victim), ZoneKind::Graveyard, "gear gone, wounds fatal");
        g.assert_hash_consistent();
    }

    #[test]
    fn giott_loots_off_dwarves_and_equipment() {
        let set = fin();
        let mut g = game(&set);
        let giott = put(&mut g, &set, "Giott, King of the Dwarves", PlayerId::P0);
        let m = set.db.find_by_name("Mountain").unwrap();
        g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        for _ in 0..2 {
            g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }

        // An Equipment entering offers the loot...
        let sword = put(&mut g, &set, "Aettir and Priwen", PlayerId::P0);
        let queued =
            mtg_core::rules::queue_trigger(&mut g, giott, TriggerKind::YourArtifactEnters, Some(sword.0));
        assert_eq!(queued.len(), 1);
        // ...a non-Equipment artifact does not.
        let ramen = put(&mut g, &set, "Instant Ramen", PlayerId::P0);
        assert!(
            mtg_core::rules::queue_trigger(&mut g, giott, TriggerKind::YourArtifactEnters, Some(ramen.0))
                .is_empty(),
            "Instant Ramen is not an Equipment"
        );
        resolve_stack(&mut g);
        g.assert_hash_consistent();
    }

    #[test]
    fn beatrix_marches_all_the_gear_onto_one_creature() {
        let set = fin();
        let mut g = game(&set);
        let beatrix = put(&mut g, &set, "Beatrix, Loyal General", PlayerId::P0);
        let s1 = put(&mut g, &set, "Aettir and Priwen", PlayerId::P0);
        let s2 = put(&mut g, &set, "Phoenix Down", PlayerId::P0); // artifact, not Equipment
        let _ = s2;
        let sword2 = put(&mut g, &set, "Ultima Weapon", PlayerId::P0);
        let id = set.db.find_by_name("Beatrix, Loyal General").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx {
            source: beatrix,
            controller: PlayerId::P0,
            targets: vec![Target::Object(beatrix)],
            x: 0,
        };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::BeginCombat, beatrix, &ctx);
        assert!(matches!(r, Resolution::NeedsChoice { .. }));
        // Attach both swords through successive picks.
        let r = b.resume(&mut g, &ctx, 0, Pick::Object(s1));
        assert!(matches!(r, Resolution::NeedsChoice { .. }), "more gear remains");
        let r = b.resume(&mut g, &ctx, 0, Pick::Object(sword2));
        assert!(matches!(r, Resolution::Done), "nothing left to move");
        assert_eq!(g.objects.attached_to[s1.idx()], beatrix);
        assert_eq!(g.objects.attached_to[sword2.idx()], beatrix);
        g.assert_hash_consistent();
    }

    #[test]
    fn ward_ransoms_an_opposing_spell() {
        let set = fin();
        let mut g = game(&set);
        // P1 controls Yuna; on P1's turn she has ward {2}.
        let yuna = put(&mut g, &set, "Yuna, Hope of Spira", PlayerId::P1);
        g.set_active(PlayerId::P1);
        // P0 tries to Overkill her with exactly enough mana for the spell.
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        put(&mut g, &set, "Swamp", PlayerId::P0);
        put(&mut g, &set, "Swamp", PlayerId::P0);
        let id = set.db.find_by_name("Overkill").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_priority(PlayerId::P0);
        g.set_step(mtg_core::ids::Step::Upkeep); // instant-speed window on P1's turn

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(yuna)]))
            .expect("Overkill can target her — ward is a tax, not hexproof")
            .clone();
        apply_action(&mut g, &cast);

        // The ward trigger is pending; resolve it: the *caster* faces the
        // ransom.
        settle(&mut g);
        resolve_stack_until_choice(&mut g);
        let pending = mtg_core::rules::pending_choice(&g).expect("ward ransom");
        assert_eq!(pending.1, PlayerId::P0, "the spell's controller pays");

        // Branch A: pay {2} (two swamps remain untapped).
        let actions = legal_actions(&g, &c);
        let pay = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("paying is possible")
            .clone();
        apply_action(&mut g, &pay);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(yuna), "paid: Overkill resolves and kills her");
        g.assert_hash_consistent();

        // Branch B: decline — the spell dies instead.
        let mut g = game(&set);
        let yuna = put(&mut g, &set, "Yuna, Hope of Spira", PlayerId::P1);
        g.set_active(PlayerId::P1);
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_priority(PlayerId::P0);
        g.set_step(mtg_core::ids::Step::Upkeep);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        settle(&mut g);
        // Every swamp went into casting: the ransom is unpayable, so the
        // ward counters outright without offering a hollow decision.
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(spell), ZoneKind::Graveyard, "countered by the ward");
        assert!(g.on_battlefield(yuna), "she stands");
        g.assert_hash_consistent();
    }

    /// Advance until a suspended pick exists, resolving whatever is on the
    /// stack in the meantime.
    fn resolve_stack_until_choice(g: &mut Game) {
        let c = ConstraintSet::new();
        for _ in 0..64 {
            if mtg_core::rules::pending_choice(g).is_some() {
                return;
            }
            if !mtg_core::rules::advance_to_decision(g, &c) {
                return;
            }
            // The suspension can appear *inside* that advance call; stop
            // before the fallback below eats the first pick.
            if mtg_core::rules::pending_choice(g).is_some() {
                return;
            }
            let actions = legal_actions(g, &c);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::OrderTriggers(_)))
                .or_else(|| actions.iter().find(|a| matches!(a, Action::PassPriority)))
                .cloned()
                .unwrap_or_else(|| actions[0].clone());
            apply_action(g, &choice);
        }
    }

    #[test]
    fn raubahn_ward_costs_life_and_his_trigger_moves_gear() {
        let set = fin();
        let mut g = game(&set);
        let raubahn = put(&mut g, &set, "Raubahn, Bull of Ala Mhigo", PlayerId::P1);
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let id = set.db.find_by_name("Overkill").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        settle(&mut g);
        resolve_stack_until_choice(&mut g);
        let life = g.players[PlayerId::P0.idx()].life;
        let pay = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("life payment offered")
            .clone();
        apply_action(&mut g, &pay);
        assert_eq!(
            g.players[PlayerId::P0.idx()].life,
            life - 2,
            "paid life equal to his power"
        );
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(raubahn), "and the spell still resolved");
        g.assert_hash_consistent();
    }

    #[test]
    fn yunas_finality_counter_exiles_on_death() {
        let set = fin();
        let mut g = game(&set);
        let yuna = put(&mut g, &set, "Yuna, Hope of Spira", PlayerId::P0);
        // A dead enchantment creature in the graveyard: Summon: Shiva.
        let shiva_id = set.db.find_by_name("Summon: Shiva").unwrap();
        let shiva = g.create_object(shiva_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);

        let id = set.db.find_by_name("Yuna, Hope of Spira").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx {
            source: yuna,
            controller: PlayerId::P0,
            targets: vec![Target::Object(shiva)],
            x: 0,
        };
        b.resolve_trigger(&mut g, TriggerKind::EndStep, yuna, &ctx);
        assert!(g.on_battlefield(shiva), "reanimated");
        assert!(g.keywords(shiva).has(Keywords::EXILES_WHEN_DYING), "finality counter");

        mtg_core::rules::destroy_permanent(&mut g, shiva);
        assert_eq!(g.zone_of(shiva), ZoneKind::Exile, "finality: exiled, not dead");
        g.assert_hash_consistent();
    }

    #[test]
    fn misc_sweep_two_batch() {
        let set = fin();

        // Demon Wall: cannot attack bare, can with any counter.
        let mut g = game(&set);
        let wall = put(&mut g, &set, "Demon Wall", PlayerId::P0);
        assert!(!mtg_core::rules::can_attack(&g, wall), "a defender");
        mtg_core::rules::put_plus_counters(&mut g, wall, 1);
        assert!(mtg_core::rules::can_attack(&g, wall), "counters wake it up");

        // Sazh: bless-then-double through the counter funnel.
        let mut g = game(&set);
        let sazh = put(&mut g, &set, "Sazh Katzroy", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.add_plus_counters(toad, 2);
        let id = set.db.find_by_name("Sazh Katzroy").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx {
            source: sazh,
            controller: PlayerId::P0,
            targets: vec![Target::Object(toad)],
            x: 0,
        };
        let r = b.resolve_trigger_staged(&mut g, TriggerKind::Attacks, sazh, &ctx);
        assert!(matches!(r, Resolution::Done));
        assert_eq!(g.objects.plus_counters[toad.idx()], 6, "(2+1) doubled");

        // Sahagin: a four-mana spell makes it unblockable for the turn.
        let mut g = game(&set);
        let fish = put(&mut g, &set, "Sahagin", PlayerId::P0);
        let blocker = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        mtg_core::rules::queue_trigger(&mut g, fish, TriggerKind::CastNoncreature, Some(5));
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[fish.idx()], 1);
        assert!(!mtg_core::rules::can_block(&g, blocker, fish), "can't be blocked");
        g.clear_eot_effects();
        assert!(mtg_core::rules::can_block(&g, blocker, fish), "only for the turn");
        g.assert_hash_consistent();
    }

    #[test]
    fn swallowed_by_leviathan_ransoms_after_the_surveil() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..3 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        // My library: two cards to surveil into the yard, growing the ransom.
        let m = set.db.find_by_name("Mountain").unwrap();
        for _ in 0..2 {
            g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        // The victim spell on the stack; P1 has one untapped land — enough
        // for {1} but not {2}.
        put(&mut g, &set, "Swamp", PlayerId::P1);
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let victim = g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Stack, PlayerId::P1), false);
        let id = set.db.find_by_name("Swallowed by Leviathan").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(victim)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);

        // Surveil both cards into the graveyard: ransom becomes {2}.
        for _ in 0..2 {
            let yard_pick = legal_actions(&g, &c)
                .iter()
                .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
                .expect("surveil pick")
                .clone();
            apply_action(&mut g, &yard_pick);
        }
        // {2} with one land: unpayable — countered outright, no choice.
        assert!(mtg_core::rules::pending_choice(&g).is_none(), "no hollow decision");
        assert_eq!(g.zone_of(victim), ZoneKind::Graveyard, "swallowed");
        g.assert_hash_consistent();
    }

    #[test]
    fn per_turn_state_gates_and_resets() {
        let set = fin();

        // Vivi: any-split mana burst, once a turn, own turn only.
        let mut g = game(&set);
        let vivi = put(&mut g, &set, "Vivi Ornitier", PlayerId::P0);
        mtg_core::rules::put_plus_counters(&mut g, vivi, 2); // 0/3 -> power 2
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let splits: Vec<_> = legal_actions(&g, &c)
            .iter()
            .filter(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == vivi))
            .cloned()
            .collect();
        assert_eq!(splits.len(), 3, "power two: UU, UR, RR");
        let ur = splits
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { index: 1, .. }))
            .unwrap()
            .clone();
        apply_action(&mut g, &ur);
        let pool = g.players[PlayerId::P0.idx()].pool;
        assert_eq!(pool.colored[Color::Blue as usize], 1);
        assert_eq!(pool.colored[Color::Red as usize], 1);
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == vivi)),
            "once each turn"
        );

        // G'raha: first casualty draws, second does not; queue gate consumed
        // even before resolution.
        let mut g = game(&set);
        let graha = put(&mut g, &set, "G'raha Tia", PlayerId::P0);
        let a = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let b2 = put(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        let m = set.db.find_by_name("Mountain").unwrap();
        for _ in 0..3 {
            g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        mtg_core::rules::destroy_permanent(&mut g, a);
        mtg_core::rules::destroy_permanent(&mut g, b2);
        assert_eq!(
            g.zone(ZoneKind::PendingTrigger, PlayerId::P0).len(),
            1,
            "only the first death queued the Eye"
        );
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "one draw");
        let _ = graha;

        // Hope: end step converts the turn's gains into mill.
        let mut g = game(&set);
        let hope = put(&mut g, &set, "Hope Estheim", PlayerId::P0);
        for _ in 0..5 {
            g.create_object(m, PlayerId::P1, ZoneKey::new(ZoneKind::Library, PlayerId::P1), false);
        }
        mtg_core::rules::gain_life(&mut g, PlayerId::P0, 3);
        let id = set.db.find_by_name("Hope Estheim").unwrap();
        let b = set.behaviors.get(set.db.get(id).behavior).unwrap();
        let ctx = ResolveCtx { source: hope, controller: PlayerId::P0, targets: vec![], x: 0 };
        b.resolve_trigger(&mut g, TriggerKind::EndStep, hope, &ctx);
        assert_eq!(g.library(PlayerId::P1).len(), 2, "milled three");
        g.assert_hash_consistent();
    }

    #[test]
    fn misc_sweep_three_batch() {
        let set = fin();

        // Deadly Embrace counts the whole turn's deaths, including its own.
        let mut g = game(&set);
        for _ in 0..5 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let earlier = put(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        mtg_core::rules::destroy_permanent(&mut g, earlier);
        let m = set.db.find_by_name("Mountain").unwrap();
        for _ in 0..3 {
            g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        let victim = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let id = set.db.find_by_name("Deadly Embrace").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(victim)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert!(!g.on_battlefield(victim));
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "two deaths this turn, two draws");

        // Louisoix's Sacrifice counters a triggered ability on the stack.
        let mut g = game(&set);
        let rex = put(&mut g, &set, "Balamb T-Rexaur", PlayerId::P1);
        let queued = mtg_core::rules::queue_trigger(&mut g, rex, TriggerKind::EntersBattlefield, None);
        let ability = queued[0];
        mtg_core::rules::stack_pending_of(&mut g, PlayerId::P1);
        assert_eq!(g.zone_of(ability), ZoneKind::Stack);
        for _ in 0..3 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        let id = set.db.find_by_name("Louisoix's Sacrifice").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_priority(PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        let p1_life = g.players[PlayerId::P1.idx()].life;
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 1, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(ability)]))
            .expect("the pay-{2} mode can counter the trigger")
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert_ne!(g.zone_of(ability), ZoneKind::Stack, "trigger countered");
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, p1_life, "no life gained");

        // Delivery Moogle picks across two zones, shuffling only for library
        // finds.
        let mut g = game(&set);
        let down = set.db.find_by_name("Phoenix Down").unwrap(); // artifact, mv 1
        let in_grave = g.create_object(down, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        let moogle = put(&mut g, &set, "Delivery Moogle", PlayerId::P0);
        mtg_core::rules::on_permanent_entered(&mut g, moogle);
        settle(&mut g);
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == in_grave))
            .expect("graveyard finds count too")
            .clone();
        apply_action(&mut g, &pick);
        assert_eq!(g.zone_of(in_grave), ZoneKind::Hand);
        g.assert_hash_consistent();
    }

    #[test]
    fn play_from_elsewhere_batch() {
        let set = fin();
        let c = ConstraintSet::new();

        // Haste Magic exiles the top card and leaves it playable.
        let mut g = game(&set);
        for _ in 0..2 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let toad_in_lib = {
            let id = set.db.find_by_name("Gigantoad").unwrap();
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false)
        };
        let mine = put(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        let id = set.db.find_by_name("Haste Magic").unwrap();
        let spell = g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(mine)]))
            .unwrap()
            .clone();
        apply_action(&mut g, &cast);
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.zone_of(toad_in_lib), ZoneKind::Exile);

        // The exiled Gigantoad is castable — given mana.
        for _ in 0..4 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let cast_exiled = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == toad_in_lib))
            .expect("playable from exile")
            .clone();
        apply_action(&mut g, &cast_exiled);
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.on_battlefield(toad_in_lib), "impulse-cast onto the battlefield");

        // Lunar Whale: the top card opens up only after it attacked.
        let mut g = game(&set);
        let whale = put(&mut g, &set, "The Lunar Whale", PlayerId::P0);
        for _ in 0..5 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let top = {
            let id = set.db.find_by_name("Gigantoad").unwrap();
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false)
        };
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_priority(PlayerId::P0);
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, .. } if *card == top)),
            "no attack, no library casts"
        );
        g.add_flag(whale, mtg_core::state::ObjFlags::ATTACKED_THIS_TURN);
        assert!(
            legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, .. } if *card == top)),
            "after attacking, the top is castable"
        );

        // Noctis: an artifact climbs out of the graveyard for 3 life, and
        // dies for good next time.
        let mut g = game(&set);
        put(&mut g, &set, "Noctis, Prince of Lucis", PlayerId::P0);
        for _ in 0..7 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let giant_id = set.db.find_by_name("Iron Giant").unwrap();
        let dead_giant =
            g.create_object(giant_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        let life = g.players[PlayerId::P0.idx()].life;
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == dead_giant))
            .expect("Noctis grants the graveyard cast")
            .clone();
        apply_action(&mut g, &cast);
        assert_eq!(g.players[PlayerId::P0.idx()].life, life - 3, "the tax");
        mtg_core::rules::resolve_top(&mut g);
        assert!(g.on_battlefield(dead_giant));
        assert!(
            g.keywords(dead_giant).has(Keywords::EXILES_WHEN_DYING),
            "finality counter on arrival"
        );
        mtg_core::rules::destroy_permanent(&mut g, dead_giant);
        assert_eq!(g.zone_of(dead_giant), ZoneKind::Exile, "gone for good");

        // Zell: extra land drop, land-count power.
        let mut g = game(&set);
        let zell = put(&mut g, &set, "Zell Dincht", PlayerId::P0);
        let m = set.db.find_by_name("Mountain").unwrap();
        let l1 = g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let l2 = g.create_object(m, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::PlayLand(l1));
        assert!(
            legal_actions(&g, &c).iter().any(|a| matches!(a, Action::PlayLand(o) if *o == l2)),
            "a second land drop"
        );
        apply_action(&mut g, &Action::PlayLand(l2));
        assert_eq!(mtg_core::rules::derived_pt(&g, zell), (2, 3), "0/3 plus two lands");
        g.assert_hash_consistent();
    }

    #[test]
    fn leaving_the_battlefield_strips_battlefield_state() {
        let set = fin();
        let mut g = game(&set);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.add_flag(toad, mtg_core::state::ObjFlags::TAPPED);
        g.add_plus_counters(toad, 2);
        g.add_damage(toad, 1);
        g.set_stun_counters(toad, 1);
        g.add_counter_keywords(toad, Keywords::INDESTRUCTIBLE);
        g.pump_until_eot(toad, 3, 3);

        g.move_to_zone(toad, ZoneKey::new(ZoneKind::Hand, PlayerId::P0));
        assert!(!g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "bounced untapped");
        assert_eq!(g.objects.plus_counters[toad.idx()], 0, "counters do not follow");
        assert_eq!(g.objects.damage[toad.idx()], 0);
        assert_eq!(g.objects.stun_counters[toad.idx()], 0);
        assert_eq!(g.objects.counter_keywords[toad.idx()], 0);
        assert_eq!(g.objects.eot_power[toad.idx()], 0);
        g.assert_hash_consistent();
    }

    #[test]
    fn zidane_threatens_and_treasures_when_control_reverts() {
        let set = fin();
        let mut g = game(&set);
        // Libraries so the next draw steps do not deck anyone.
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..10 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.add_flag(toad, mtg_core::state::ObjFlags::TAPPED);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let id = set.db.find_by_name("Zidane, Tantalus Thief").unwrap();
        let zidane = g.create_object(
            id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.add_flag(zidane, mtg_core::state::ObjFlags::SUMMONING_SICK);
        mtg_core::rules::on_permanent_entered(&mut g, zidane);
        resolve_stack(&mut g);

        assert_eq!(g.controller(toad), PlayerId::P0, "threatened");
        assert!(!g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "untapped by the theft");
        assert!(
            g.has_flag(toad, mtg_core::state::ObjFlags::SUMMONING_SICK),
            "not under the thief's control since the turn began (CR 302.6)"
        );
        let kw = mtg_core::rules::derived_keywords(&g, toad);
        assert!(kw.has(Keywords::LIFELINK) && kw.has(Keywords::HASTE));
        g.assert_hash_consistent();

        // Turn ends: cleanup gives the toad back, and that revert is an
        // opponent gaining control of a permanent from you — the Treasure
        // clause pays out during the cleanup trigger round (CR 514.3a).
        pass_turn(&mut g);
        assert_eq!(g.controller(toad), PlayerId::P1, "returned at cleanup");
        // (The revert marks the toad summoning-sick, but pass_turn has already
        // run P1's untap step, which rightly clears it for its new turn.)
        let treasures = count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Treasure");
        assert_eq!(treasures, 1, "the revert pays out");
        g.assert_hash_consistent();
    }

    #[test]
    fn unexpected_request_lends_an_equipment_until_end_step() {
        let set = fin();
        let mut g = game(&set);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let fist = put(&mut g, &set, "Monk's Fist", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let id = set.db.find_by_name("Unexpected Request").unwrap();
        let spell = g.create_object(
            id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(toad)]))
            .expect("Unexpected Request castable at the opposing creature")
            .clone();
        apply_action(&mut g, &cast);
        settle(&mut g);

        // "You may attach an Equipment you control" is a real pick.
        let actions = legal_actions(&g, &c);
        assert!(
            actions.iter().any(|a| matches!(a, Action::MakeChoice { pick: Pick::Decline, .. })),
            "declining the attach is always an option: {actions:?}"
        );
        let attach = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(o), .. } if *o == fist))
            .expect("attaching the Fist is offered")
            .clone();
        apply_action(&mut g, &attach);

        assert_eq!(g.controller(toad), PlayerId::P0, "borrowed");
        assert!(mtg_core::rules::derived_keywords(&g, toad).has(Keywords::HASTE));
        assert_eq!(g.objects.attached_to[fist.idx()], toad);
        g.assert_hash_consistent();

        // The next end step takes the Fist back; cleanup returns the toad.
        pass_turn(&mut g);
        assert!(g.objects.attached_to[fist.idx()].is_none(), "unattached at the end step");
        assert!(g.on_battlefield(fist));
        assert_eq!(g.controller(fist), PlayerId::P0, "the Fist itself never changed hands");
        assert_eq!(g.controller(toad), PlayerId::P1, "the toad went home at cleanup");
        g.assert_hash_consistent();
    }

    #[test]
    fn stolen_uniform_takes_back_the_equipment_on_control_loss() {
        let set = fin();
        let mut g = game(&set);
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let fist = put(&mut g, &set, "Monk's Fist", PlayerId::P1);
        put(&mut g, &set, "Island", PlayerId::P0);
        let id = set.db.find_by_name("Stolen Uniform").unwrap();
        let spell = g.create_object(
            id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell
                    && targets.as_slice() == [Target::Object(bearer), Target::Object(fist)]))
            .expect("Stolen Uniform castable at my creature and their Equipment")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);

        assert_eq!(g.controller(fist), PlayerId::P0, "the Equipment is borrowed");
        assert_eq!(g.objects.attached_to[fist.idx()], bearer, "and strapped on");
        g.assert_hash_consistent();

        // Cleanup: control reverts to the owner — "you lose control of that
        // Equipment this turn" — and since it sits on a creature you still
        // control, the armed rider slides it off.
        pass_turn(&mut g);
        assert_eq!(g.controller(fist), PlayerId::P1, "back with its owner");
        assert!(g.objects.attached_to[fist.idx()].is_none(), "and unattached");
        assert_eq!(g.controller(bearer), PlayerId::P0, "the bearer never moved");
        g.assert_hash_consistent();
    }

    #[test]
    fn edgar_draws_per_artifact_and_rigs_the_first_flip() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        for _ in 0..5 {
            g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);
        }
        put(&mut g, &set, "Monk's Fist", PlayerId::P0);
        put(&mut g, &set, "Monk's Fist", PlayerId::P0);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let id = set.db.find_by_name("Edgar, King of Figaro").unwrap();
        let edgar = g.create_object(
            id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.add_flag(edgar, mtg_core::state::ObjFlags::SUMMONING_SICK);
        mtg_core::rules::on_permanent_entered(&mut g, edgar);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "a card per artifact");

        // Two-Headed Coin: the first flip event of the turn is all wins —
        // no matter how many coins it flips.
        assert_eq!(mtg_core::rules::flip_coins(&mut g, PlayerId::P0, 3), 3);
        assert!(g.players[PlayerId::P0.idx()].flipped_coins_this_turn);
        g.assert_hash_consistent();
    }

    #[test]
    fn gold_saucer_gambles_and_cashes_out() {
        let set = fin();
        // A rigged gamble: Edgar guarantees the turn's first flip.
        let mut g = game(&set);
        put(&mut g, &set, "Edgar, King of Figaro", PlayerId::P0);
        let saucer = put(&mut g, &set, "The Gold Saucer", PlayerId::P0);
        for _ in 0..2 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let flip = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, index: 0, .. } if *source == saucer))
            .expect("the {2}, {T} gamble is payable")
            .clone();
        apply_action(&mut g, &flip);
        resolve_stack(&mut g);
        let treasures = count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Treasure");
        assert_eq!(treasures, 1, "a won flip pays a Treasure");
        g.assert_hash_consistent();

        // Cashing out: {3}, {T}, sacrifice two artifacts draws a card.
        let mut g = game(&set);
        let saucer = put(&mut g, &set, "The Gold Saucer", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let f1 = put(&mut g, &set, "Monk's Fist", PlayerId::P0);
        let f2 = put(&mut g, &set, "Monk's Fist", PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Library, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let actions = legal_actions(&g, &c);
        let draws: Vec<Action> = actions
            .iter()
            .filter(|a| matches!(a, Action::ActivateAbility { source, index: 1, sacrifice, .. }
                if *source == saucer && sacrifice.len() == 2))
            .cloned()
            .collect();
        // Two identical Fists are one equivalence class: exactly one pairing.
        assert_eq!(draws.len(), 1, "one sacrifice pairing, not two: {draws:?}");
        apply_action(&mut g, &draws[0]);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(f1) && !g.on_battlefield(f2), "both Fists paid the cost");
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "and a card came back");
        g.assert_hash_consistent();
    }

    #[test]
    fn coin_flips_are_deterministic_functions_of_state() {
        let set = fin();
        let build = || {
            let mut g = game(&set);
            put(&mut g, &set, "Gigantoad", PlayerId::P1);
            g
        };
        let mut a = build();
        let mut b = build();
        assert_eq!(a.hash, b.hash, "identical setups hash identically");
        // No rigger on the battlefield: the flip is a pure function of the
        // state hash, the same convention as shuffle_library.
        let ra = mtg_core::rules::flip_coins(&mut a, PlayerId::P1, 1);
        let rb = mtg_core::rules::flip_coins(&mut b, PlayerId::P1, 1);
        assert_eq!(ra, rb, "same state, same flip");
        assert_eq!(a.hash, b.hash, "and the states stay in lockstep");
        a.assert_hash_consistent();
    }

    /// Apply the MakeChoice action picking a specific object.
    fn choose(g: &mut Game, o: ObjId) {
        let c = ConstraintSet::new();
        let actions = legal_actions(g, &c);
        let a = actions
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(x), .. } if *x == o))
            .unwrap_or_else(|| {
                panic!(
                    "picking {o:?} not offered; step={:?} pending={:?} offered={actions:?}",
                    g.step,
                    mtg_core::rules::pending_choice(g)
                )
            })
            .clone();
        apply_action(g, &a);
    }

    fn lib_card(g: &mut Game, set: &crate::CardSet, name: &str, p: PlayerId) -> ObjId {
        let id = set.db.find_by_name(name).unwrap_or_else(|| panic!("no card {name}"));
        g.create_object(id, p, ZoneKey::new(ZoneKind::Library, p), false)
    }

    #[test]
    fn ashe_digs_five_for_an_artifact() {
        let set = fin();
        let mut g = game(&set);
        let ashe = put(&mut g, &set, "Ashe, Princess of Dalmasca", PlayerId::P0);
        for _ in 0..3 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let fist = lib_card(&mut g, &set, "Monk's Fist", PlayerId::P0);
        lib_card(&mut g, &set, "Forest", PlayerId::P0); // top

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![ashe]));
        resolve_stack_until_choice(&mut g);
        choose(&mut g, fist);
        resolve_stack(&mut g);

        assert!(g.hand(PlayerId::P0).contains(&fist), "the artifact is revealed to hand");
        assert_eq!(g.library(PlayerId::P0).len(), 4, "the other four went under");
        g.assert_hash_consistent();
    }

    #[test]
    fn ignis_ramps_a_land_and_cooks_food() {
        let set = fin();
        let mut g = game(&set);
        lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        let forest = lib_card(&mut g, &set, "Forest", PlayerId::P0); // top

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let id = set.db.find_by_name("Ignis Scientia").unwrap();
        let ignis = g.create_object(
            id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.add_flag(ignis, mtg_core::state::ObjFlags::SUMMONING_SICK);
        mtg_core::rules::on_permanent_entered(&mut g, ignis);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, forest);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(forest), "the land is put onto the battlefield");
        assert!(g.has_flag(forest, mtg_core::state::ObjFlags::TAPPED), "tapped");
        assert_eq!(g.library(PlayerId::P0).len(), 2, "the toads went under");

        // The kitchen: exile a creature card from a graveyard, cook a Food.
        g.clear_flag(ignis, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let dead = set.db.find_by_name("Gigantoad").unwrap();
        let corpse =
            g.create_object(dead, PlayerId::P1, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1), false);
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Island", PlayerId::P0);
        put(&mut g, &set, "Plains", PlayerId::P0);
        let c = ConstraintSet::new();
        let cook = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == ignis && targets.as_slice() == [Target::Object(corpse)]))
            .expect("the recipe is offered")
            .clone();
        apply_action(&mut g, &cook);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(corpse), ZoneKind::Exile, "the ingredient is exiled");
        let foods = count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Food");
        assert_eq!(foods, 1, "a creature ingredient makes a Food");
        g.assert_hash_consistent();
    }

    #[test]
    fn food_token_feeds_its_controller() {
        let set = fin();
        let mut g = game(&set);
        let food = put(&mut g, &set, "Food", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Island", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let eat = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == food))
            .expect("eating is offered")
            .clone();
        apply_action(&mut g, &eat);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(food), "the Food is eaten");
        assert_eq!(g.players[PlayerId::P0.idx()].life, 23, "and it was nourishing");
        g.assert_hash_consistent();
    }

    #[test]
    fn gilgamesh_arms_himself_from_the_top_six() {
        let set = fin();
        let mut g = game(&set);
        for _ in 0..4 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let f1 = lib_card(&mut g, &set, "Monk's Fist", PlayerId::P0);
        let f2 = lib_card(&mut g, &set, "Monk's Fist", PlayerId::P0); // top

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let id = set.db.find_by_name("Gilgamesh, Master-at-Arms").unwrap();
        let gil = g.create_object(
            id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Battlefield, PlayerId::P0),
            false,
        );
        g.add_flag(gil, mtg_core::state::ObjFlags::SUMMONING_SICK);
        mtg_core::rules::on_permanent_entered(&mut g, gil);

        resolve_stack_until_choice(&mut g);
        choose(&mut g, f2); // put the first Equipment
        choose(&mut g, f1); // and the second
        // No Equipment left in the window: the leftovers go under and the
        // reflexive attach opens — Gilgamesh is himself the Samurai. The two
        // placed Fists are interchangeable, so the pick collapses to one
        // class representative (the first in battlefield order).
        choose(&mut g, f2); // attach the representative...
        choose(&mut g, gil); // ...to Gilgamesh
        // Job select now has its say: each Fist's own ETB was queued when it
        // hit the battlefield, and resolves *after* Gilgamesh's trigger —
        // creating a Hero and re-attaching the Fist to it (CR 603.3).
        resolve_stack(&mut g);

        assert!(g.on_battlefield(f1) && g.on_battlefield(f2), "both Equipment deployed");
        let heroes: Vec<_> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| g.card(o).name == "Hero")
            .collect();
        assert_eq!(heroes.len(), 2, "each Fist's Job select made a Hero");
        assert!(
            heroes.contains(&g.objects.attached_to[f1.idx()])
                && heroes.contains(&g.objects.attached_to[f2.idx()]),
            "the later Job-select ETBs re-attach both Fists onto their Heroes"
        );
        assert_eq!(g.library(PlayerId::P0).len(), 4, "the rest went under");
        assert_eq!(g.objects.turn_marks[f1.idx()] & (1 << 4), 0, "scratch marks cleared");
        assert_eq!(g.objects.turn_marks[f2.idx()] & (1 << 4), 0, "scratch marks cleared");
        g.assert_hash_consistent();
    }

    #[test]
    fn regalia_reveals_down_to_a_land() {
        let set = fin();
        let mut g = game(&set);
        let regalia = put(&mut g, &set, "The Regalia", PlayerId::P0);
        g.add_flag(regalia, mtg_core::state::ObjFlags::ANIMATED); // crewed earlier
        let deep = lib_card(&mut g, &set, "Forest", PlayerId::P0); // below the land: never revealed
        let land = lib_card(&mut g, &set, "Island", PlayerId::P0);
        let t1 = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        let t2 = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0); // top

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![regalia]));
        resolve_stack(&mut g);

        assert!(g.on_battlefield(land), "first land revealed is ramped in");
        assert!(g.has_flag(land, mtg_core::state::ObjFlags::TAPPED));
        let lib = g.library(PlayerId::P0).to_vec();
        assert_eq!(lib.len(), 3, "two toads under, the deep Forest untouched");
        assert_eq!(*lib.last().unwrap(), deep, "unrevealed cards stay on top");
        assert!(lib.contains(&t1) && lib.contains(&t2));
        g.assert_hash_consistent();
    }

    #[test]
    fn commune_with_beavers_digs_and_orders_the_rest() {
        let set = fin();
        let mut g = game(&set);
        put(&mut g, &set, "Forest", PlayerId::P0);
        let toad = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        let isl = lib_card(&mut g, &set, "Island", PlayerId::P0);
        let mtn = lib_card(&mut g, &set, "Mountain", PlayerId::P0); // top
        let id = set.db.find_by_name("Commune with Beavers").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, toad); // reveal the creature to hand
        choose(&mut g, isl); // bottom the Island first...
        resolve_stack(&mut g); // ...and the Mountain is forced under after it

        assert!(g.hand(PlayerId::P0).contains(&toad));
        let lib = g.library(PlayerId::P0).to_vec();
        // Sequential bottoming: each card goes *under* the previous one, so
        // the forced last card ends up bottom-most.
        assert_eq!(lib[0], mtn, "bottomed last: bottom-most");
        assert_eq!(lib[1], isl, "bottomed first sits above it");
        g.assert_hash_consistent();
    }

    #[test]
    fn memories_returning_lets_the_opponent_meddle() {
        let set = fin();
        let mut g = game(&set);
        for name in ["Forest", "Island"] {
            put(&mut g, &set, name, PlayerId::P0);
            put(&mut g, &set, name, PlayerId::P0);
        }
        let c1 = lib_card(&mut g, &set, "Forest", PlayerId::P0);
        let c2 = lib_card(&mut g, &set, "Island", PlayerId::P0);
        let c3 = lib_card(&mut g, &set, "Mountain", PlayerId::P0);
        let c4 = lib_card(&mut g, &set, "Plains", PlayerId::P0);
        let c5 = lib_card(&mut g, &set, "Swamp", PlayerId::P0); // top
        let id = set.db.find_by_name("Memories Returning").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack_until_choice(&mut g);

        // You, them, you, them — the machinery hands the pick to the right
        // player at each step.
        assert_eq!(mtg_core::rules::pending_choice(&g).unwrap().1, PlayerId::P0);
        choose(&mut g, c5); // yours, to hand
        assert_eq!(mtg_core::rules::pending_choice(&g).unwrap().1, PlayerId::P1);
        choose(&mut g, c1); // theirs, to the bottom
        assert_eq!(mtg_core::rules::pending_choice(&g).unwrap().1, PlayerId::P0);
        choose(&mut g, c4); // yours, to hand
        assert_eq!(mtg_core::rules::pending_choice(&g).unwrap().1, PlayerId::P1);
        choose(&mut g, c2); // theirs, to the bottom
        resolve_stack(&mut g); // the last one is yours automatically

        let hand = g.hand(PlayerId::P0).to_vec();
        assert!(hand.contains(&c5) && hand.contains(&c4) && hand.contains(&c3), "three to hand");
        let lib = g.library(PlayerId::P0).to_vec();
        // Each bottomed card goes under the previous one.
        assert_eq!(lib, vec![c2, c1], "the opponent's discards sit on the bottom");
        g.assert_hash_consistent();
    }

    /// Enter a permanent through the real door at a main phase.
    fn enter(g: &mut Game, set: &crate::CardSet, name: &str, p: PlayerId) -> ObjId {
        let id = set.db.find_by_name(name).unwrap_or_else(|| panic!("no card {name}"));
        let o = g.create_object(id, p, ZoneKey::new(ZoneKind::Battlefield, p), false);
        g.add_flag(o, mtg_core::state::ObjFlags::SUMMONING_SICK);
        mtg_core::rules::on_permanent_entered(g, o);
        o
    }

    #[test]
    fn tidus_counts_artifacts_and_taps_defenders() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let tidus = put(&mut g, &set, "Tidus, Blitzball Star", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        // A second untapped defender keeps a real blocks decision on the
        // table, so the turn machine stops inside the turn for the asserts.
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);
        enter(&mut g, &set, "Food", PlayerId::P0);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[tidus.idx()], 1, "an artifact entered");

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        apply_action(&mut g, &Action::DeclareAttackers(vec![tidus]));
        settle(&mut g);
        // Two possible victims: the tap trigger targets on stacking.
        let c = ConstraintSet::new();
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the toad is a target option")
            .clone();
        apply_action(&mut g, &pick);
        resolve_stack(&mut g);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "attack trigger taps");
        g.assert_hash_consistent();
    }

    #[test]
    fn locke_loots_on_connecting() {
        let set = fin();
        let mut g = game(&set);
        let locke = put(&mut g, &set, "Locke Cole", PlayerId::P0);
        let a = lib_card(&mut g, &set, "Forest", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        mtg_core::rules::queue_trigger(
            &mut g,
            locke,
            TriggerKind::CombatDamageToPlayer,
            Some(locke.0),
        );
        resolve_stack_until_choice(&mut g);
        choose(&mut g, a); // drew the Forest, discard it back
        resolve_stack(&mut g);
        assert!(g.hand(PlayerId::P0).is_empty());
        assert_eq!(g.zone(ZoneKind::Graveyard, PlayerId::P0).len(), 1);
        g.assert_hash_consistent();
    }

    #[test]
    fn seymour_flux_tithes_at_upkeep() {
        let set = fin();
        let mut g = game(&set);
        let seymour = put(&mut g, &set, "Seymour Flux", PlayerId::P0);
        lib_card(&mut g, &set, "Forest", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        mtg_core::rules::queue_trigger(&mut g, seymour, TriggerKind::Upkeep, None);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let pay = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("paying is offered")
            .clone();
        apply_action(&mut g, &pay);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P0.idx()].life, 19, "paid 1 life");
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "drew");
        assert_eq!(g.objects.plus_counters[seymour.idx()], 1, "and grew");
        g.assert_hash_consistent();
    }

    #[test]
    fn starting_town_is_only_hasty_early() {
        let set = fin();
        let mut g = game(&set);
        g.set_active(PlayerId::P0);
        g.set_turn(3); // P0's second turn
        let early = enter(&mut g, &set, "Starting Town", PlayerId::P0);
        assert!(!g.has_flag(early, mtg_core::state::ObjFlags::TAPPED), "turn two: untapped");
        g.set_turn(7); // P0's fourth turn
        let late = enter(&mut g, &set, "Starting Town", PlayerId::P0);
        assert!(g.has_flag(late, mtg_core::state::ObjFlags::TAPPED), "turn four: tapped");
        g.set_turn(4); // P1's turn: not yours at all
        g.set_active(PlayerId::P1);
        let offturn = enter(&mut g, &set, "Starting Town", PlayerId::P0);
        assert!(g.has_flag(offturn, mtg_core::state::ObjFlags::TAPPED), "opponent's turn: tapped");
        g.assert_hash_consistent();
    }

    #[test]
    fn town_greeter_shops_the_mill() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        let town = lib_card(&mut g, &set, "Gohn, Town of Ruin", PlayerId::P0);
        lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        lib_card(&mut g, &set, "Gigantoad", PlayerId::P0); // top
        enter(&mut g, &set, "Town Greeter", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, town);
        resolve_stack(&mut g);
        assert!(g.hand(PlayerId::P0).contains(&town), "the Town came to hand");
        assert_eq!(g.players[PlayerId::P0.idx()].life, 22, "and paid out 2 life");
        assert_eq!(g.zone(ZoneKind::Graveyard, PlayerId::P0).len(), 3);
        g.assert_hash_consistent();
    }

    #[test]
    fn self_destruct_blows_both_ways() {
        let set = fin();
        let mut g = game(&set);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        put(&mut g, &set, "Mountain", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        let id = set.db.find_by_name("Self-Destruct").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell
                    && targets.as_slice() == [Target::Object(toad), Target::Player(PlayerId::P1)]))
            .expect("castable at my toad and their face")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, 16, "4 power to the face");
        assert!(!g.on_battlefield(toad), "and 4 to its own 4 toughness");
        g.assert_hash_consistent();
    }

    #[test]
    fn rook_turret_loots_on_other_artifacts() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        put(&mut g, &set, "Rook Turret", PlayerId::P0);
        let a = lib_card(&mut g, &set, "Forest", PlayerId::P0);
        enter(&mut g, &set, "Food", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let draw = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("drawing is optional but offered")
            .clone();
        apply_action(&mut g, &draw);
        choose(&mut g, a); // and the loot discards it
        resolve_stack(&mut g);
        assert!(g.hand(PlayerId::P0).is_empty());
        assert_eq!(g.zone(ZoneKind::Graveyard, PlayerId::P0).len(), 1);
        g.assert_hash_consistent();
    }

    #[test]
    fn aerith_grows_then_bequeaths_her_counters() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let aerith = put(&mut g, &set, "Aerith Gainsborough", PlayerId::P0);
        let zidane = put(&mut g, &set, "Zidane, Tantalus Thief", PlayerId::P0);
        mtg_core::rules::gain_life(&mut g, PlayerId::P0, 2);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[aerith.idx()], 1, "life gain fed her");

        mtg_core::rules::put_plus_counters(&mut g, aerith, 2); // 3 total
        mtg_core::rules::destroy_permanent(&mut g, aerith);
        resolve_stack(&mut g);
        assert_eq!(
            g.objects.plus_counters[zidane.idx()],
            3,
            "her dies trigger carries the last-known count"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn rinoa_summons_angelo_and_fires_the_cannon() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        // An opposing untapped creature keeps a blocks decision pending so
        // the machine stops before cleanup wipes the pump.
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);
        let rinoa = enter(&mut g, &set, "Rinoa Heartilly", PlayerId::P0);
        resolve_stack(&mut g);
        let angelo = count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Angelo");
        assert_eq!(angelo, 1, "Angelo arrives with her");

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        apply_action(&mut g, &Action::DeclareAttackers(vec![rinoa]));
        settle(&mut g);
        // Target choice as the trigger stacks: the toad or Angelo — pick the
        // toad. Three creatures on her side make it +3/+3.
        let c = ConstraintSet::new();
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the toad is a target option")
            .clone();
        apply_action(&mut g, &pick);
        resolve_stack(&mut g);
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (7, 7), "+3/+3 from three creatures");
        g.assert_hash_consistent();
    }

    #[test]
    fn chocobo_racetrack_hatches_on_landfall() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        put(&mut g, &set, "Chocobo Racetrack", PlayerId::P0);
        enter(&mut g, &set, "Forest", PlayerId::P0);
        resolve_stack(&mut g);
        assert_eq!(count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Bird"), 1);
        g.assert_hash_consistent();
    }

    #[test]
    fn gladiolus_fetches_and_pumps() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let deep = lib_card(&mut g, &set, "Forest", PlayerId::P0);
        lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        // A playable land in hand parks a main-phase decision, stopping the
        // machine inside the turn while the until-EOT pump is checkable.
        let hand_id = set.db.find_by_name("Forest").unwrap();
        g.create_object(hand_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        enter(&mut g, &set, "Gladiolus Amicitia", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, deep); // fetch the buried Forest
        // Its arrival is landfall: Gladiolus targets another creature — the
        // toad is the only legal one, so the trigger auto-fills and resolves.
        resolve_stack(&mut g);
        assert!(g.on_battlefield(deep), "fetched to the battlefield");
        assert!(g.has_flag(deep, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(mtg_core::rules::derived_pt(&g, toad), (6, 6), "landfall +2/+2");
        assert!(mtg_core::rules::derived_keywords(&g, toad).has(Keywords::TRAMPLE));
        g.assert_hash_consistent();
    }

    #[test]
    fn stiltzkin_donates_for_a_card() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let stiltzkin = put(&mut g, &set, "Stiltzkin, Moogle Merchant", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Island", PlayerId::P0);
        lib_card(&mut g, &set, "Forest", PlayerId::P0);
        let c = ConstraintSet::new();
        let donate = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == stiltzkin && targets.as_slice() == [Target::Object(toad)]))
            .expect("the donation is offered")
            .clone();
        apply_action(&mut g, &donate);
        resolve_stack(&mut g);
        assert_eq!(g.controller(toad), PlayerId::P1, "the toad changed hands for good");
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "and the merchant profited");
        g.assert_hash_consistent();
    }

    #[test]
    fn squall_rewards_lone_attacks_and_reanimates() {
        let set = fin();
        let mut g = game(&set);
        let squall = put(&mut g, &set, "Squall, SeeD Mercenary", PlayerId::P0);
        put(&mut g, &set, "Gigantoad", PlayerId::P0); // stays home
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // may block: parks a decision
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![squall]));
        resolve_stack(&mut g);
        assert!(
            mtg_core::rules::derived_keywords(&g, squall).has(Keywords::DOUBLE_STRIKE),
            "attacking alone grants double strike"
        );

        // Connecting brings back something cheap — but not something at
        // four mana: the filter is "mana value 3 or less".
        let mut g = game(&set);
        let squall = put(&mut g, &set, "Squall, SeeD Mercenary", PlayerId::P0);
        let guard_id = set.db.find_by_name("Dwarven Castle Guard").unwrap(); // {1}{W}: mv 2
        let corpse = g.create_object(
            guard_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let toad_id = set.db.find_by_name("Gigantoad").unwrap(); // {3}{G}: mv 4
        let too_big = g.create_object(
            toad_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        mtg_core::rules::queue_trigger(
            &mut g,
            squall,
            TriggerKind::CombatDamageToPlayer,
            Some(squall.0),
        );
        resolve_stack(&mut g);
        assert!(g.on_battlefield(corpse), "reanimated");
        assert_eq!(g.zone_of(too_big), ZoneKind::Graveyard, "mana value four stays put");
        g.assert_hash_consistent();
    }

    #[test]
    fn a_vivi_scales_his_burst_and_pings_on_casts() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let vivi = put(&mut g, &set, "A-Vivi Ornitier", PlayerId::P0);
        let vivi_card = set.db.find_by_name("A-Vivi Ornitier").unwrap();
        let b = set.behaviors.get(set.db.get(vivi_card).behavior).unwrap();
        let base = mtg_core::rules::derived_pt(&g, vivi).0.max(0) as usize;
        assert_eq!(b.abilities(&g, vivi).len(), base + 1, "one split per point of power");

        mtg_core::rules::queue_trigger(&mut g, vivi, TriggerKind::CastNoncreature, Some(2));
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[vivi.idx()], 1, "the cast fed him");
        assert_eq!(g.players[PlayerId::P1.idx()].life, 19, "and burned the opponent");
        assert_eq!(
            b.abilities(&g, vivi).len(),
            base + 2,
            "the burst grew with his power"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn blitzball_cashes_out_only_after_a_legendary_goal() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ball = put(&mut g, &set, "Blitzball", PlayerId::P0);
        lib_card(&mut g, &set, "Forest", PlayerId::P0);
        lib_card(&mut g, &set, "Forest", PlayerId::P0);
        let c = ConstraintSet::new();
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ball)),
            "no goal, no cash-out"
        );
        g.set_legendary_damaged_this_turn(PlayerId::P1, true);
        let goal = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ball))
            .expect("the gate opens after a legendary connects")
            .clone();
        apply_action(&mut g, &goal);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(ball), "sacrificed");
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "drew two");
        g.assert_hash_consistent();
    }

    #[test]
    fn ninjas_blades_job_select_and_bearer_loot() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        // A playable land keeps a decision parked so the driver stays in
        // this turn.
        let land_id = set.db.find_by_name("Forest").unwrap();
        g.create_object(land_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let blades = enter(&mut g, &set, "Ninja's Blades", PlayerId::P0);
        resolve_stack(&mut g);
        let hero = g.objects.attached_to[blades.idx()];
        assert!(hero.is_some() && g.card(hero).name == "Hero", "Job select made a Hero");
        assert!(has_subtype(&g, hero, "Ninja"), "and the Hero moonlights as a Ninja");

        // The bearer connects: draw, discard, and the victim pays the mana
        // value of what was pitched.
        lib_card(&mut g, &set, "Forest", PlayerId::P0);
        let toad_id = set.db.find_by_name("Gigantoad").unwrap(); // mv 4
        let pitched =
            g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        mtg_core::rules::queue_trigger(
            &mut g,
            blades,
            TriggerKind::CombatDamageToPlayer,
            Some(hero.0),
        );
        resolve_stack_until_choice(&mut g);
        choose(&mut g, pitched);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, 16, "paid the toad's mana value");
        assert_eq!(g.zone_of(pitched), ZoneKind::Graveyard);
        g.assert_hash_consistent();
    }

    #[test]
    fn summoners_grimoire_unloads_on_attack() {
        let set = fin();
        let mut g = game(&set);
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let grimoire = put(&mut g, &set, "Summoner's Grimoire", PlayerId::P0);
        g.set_attached_to(grimoire, bearer);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // parks blocks
        let saga_id = set.db.find_by_name("Summon: Choco/Mog").unwrap();
        let saga =
            g.create_object(saga_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![bearer]));
        resolve_stack_until_choice(&mut g);
        choose(&mut g, saga);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(saga), "the Saga hit the battlefield");
        assert!(g.has_flag(saga, mtg_core::state::ObjFlags::TAPPED), "tapped");
        assert!(g.has_flag(saga, mtg_core::state::ObjFlags::ATTACKING), "and attacking");
        assert_eq!(g.objects.x_value[saga.idx()], 1, "with its first lore counter");
        g.assert_hash_consistent();
    }

    #[test]
    fn garnet_trades_lore_for_counters() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let garnet = put(&mut g, &set, "Garnet, Princess of Alexandria", PlayerId::P0);
        let saga = enter(&mut g, &set, "Summon: Choco/Mog", PlayerId::P0);
        resolve_stack(&mut g); // chapter I resolves
        assert_eq!(g.objects.x_value[saga.idx()], 1);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // parks blocks

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        apply_action(&mut g, &Action::DeclareAttackers(vec![garnet]));
        resolve_stack_until_choice(&mut g);
        choose(&mut g, saga);
        resolve_stack(&mut g);
        assert_eq!(g.objects.x_value[saga.idx()], 0, "a lore counter came off");
        assert_eq!(g.objects.plus_counters[garnet.idx()], 1, "and became a +1/+1 counter");
        assert_eq!(g.objects.turn_marks[saga.idx()] & (1 << 5), 0, "scratch bit cleared");
        g.assert_hash_consistent();
    }

    #[test]
    fn choco_raids_as_deep_as_the_flock() {
        let set = fin();
        let mut g = game(&set);
        let choco = put(&mut g, &set, "Choco, Seeker of Paradise", PlayerId::P0);
        let bird = put(&mut g, &set, "Bird", PlayerId::P0);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // parks blocks
        let forest = lib_card(&mut g, &set, "Forest", PlayerId::P0);
        let keeper = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0); // top
        let before = mtg_core::rules::derived_pt(&g, choco).0;

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![choco, bird]));
        resolve_stack_until_choice(&mut g);
        choose(&mut g, keeper); // two birds: look at two, keep the toad
        choose(&mut g, forest); // deploy the land tapped
        resolve_stack(&mut g);
        assert!(g.hand(PlayerId::P0).contains(&keeper));
        assert!(g.on_battlefield(forest) && g.has_flag(forest, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(
            mtg_core::rules::derived_pt(&g, choco).0,
            before + 1,
            "his own landfall pumped the raid"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn sin_dredges_until_it_hits_a_nonland() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        // Graveyard: a land and a creature. Whichever the random pick takes
        // first, the repeat clause guarantees the creature comes out — a
        // land hit keeps the process going.
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let dead_toad = g.create_object(
            toad_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let forest_id = set.db.find_by_name("Forest").unwrap();
        g.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0), false);
        // Park a decision so the driver stays in this turn.
        g.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);

        enter(&mut g, &set, "Sin, Spira's Punishment", PlayerId::P0);
        resolve_stack(&mut g);

        assert_eq!(g.zone_of(dead_toad), ZoneKind::Exile, "the creature card is exiled");
        let toad_tokens: Vec<ObjId> = g
            .battlefield()
            .iter()
            .copied()
            .filter(|&o| {
                g.card(o).name == "Gigantoad" && g.has_flag(o, mtg_core::state::ObjFlags::TOKEN)
            })
            .collect();
        assert_eq!(toad_tokens.len(), 1, "and copied as a token");
        assert!(
            g.has_flag(toad_tokens[0], mtg_core::state::ObjFlags::TAPPED),
            "the copy enters tapped"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn ardyn_raises_five_five_demons_and_lords_them() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ardyn = put(&mut g, &set, "Ardyn, the Usurper", PlayerId::P0);
        let bystander = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let corpse = g.create_object(
            toad_id,
            PlayerId::P1,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1),
            false,
        );
        mtg_core::rules::queue_trigger(&mut g, ardyn, TriggerKind::BeginCombat, None);
        settle(&mut g);
        // "Up to one target": the corpse or nothing — take the corpse.
        let c = ConstraintSet::new();
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(corpse)]))
            .expect("the corpse is a target option")
            .clone();
        apply_action(&mut g, &pick);
        resolve_stack(&mut g);

        assert_eq!(g.zone_of(corpse), ZoneKind::Exile);
        let demon = g
            .battlefield()
            .iter()
            .copied()
            .find(|&o| g.has_flag(o, mtg_core::state::ObjFlags::TOKEN))
            .expect("the token copy exists");
        assert_eq!(g.card(demon).name, "Gigantoad", "same card identity");
        assert_eq!(mtg_core::rules::derived_pt(&g, demon), (5, 5), "except 5/5");
        assert!(has_subtype(&g, demon, "Demon"), "and a Demon");
        assert!(!has_subtype(&g, demon, "Toad"), "its printed types are replaced");
        let kw = mtg_core::rules::derived_keywords(&g, demon);
        assert!(
            kw.has(Keywords::MENACE) && kw.has(Keywords::LIFELINK) && kw.has(Keywords::HASTE),
            "Ardyn lords his Demons"
        );
        let bkw = mtg_core::rules::derived_keywords(&g, bystander);
        assert!(!bkw.has(Keywords::MENACE), "non-Demons get nothing");
        g.assert_hash_consistent();
    }

    #[test]
    fn ether_copies_the_next_spell_with_new_targets() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ether = put(&mut g, &set, "Ether", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        let v1 = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let v2 = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);
        let overkill_id = set.db.find_by_name("Overkill").unwrap();
        let spell = g.create_object(
            overkill_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );

        // Drink the Ether: mana plus the armed watcher.
        let c = ConstraintSet::new();
        let drink = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == ether))
            .expect("the Ether is drinkable")
            .clone();
        apply_action(&mut g, &drink);
        assert_eq!(g.zone_of(ether), ZoneKind::Exile, "exiled as its cost");
        assert_eq!(g.zone(ZoneKind::Command, PlayerId::P0).len(), 1, "watcher armed");

        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(v1)]))
            .expect("Overkill castable at the toad")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack_until_choice(&mut g);
        // The watcher resolves above the spell: copy made, new target picked.
        choose(&mut g, v2);
        resolve_stack(&mut g);

        assert!(!g.on_battlefield(v1), "the original got the toad");
        assert!(!g.on_battlefield(v2), "the retargeted copy got the guard");
        assert_eq!(
            g.zone(ZoneKind::Graveyard, PlayerId::P0).len(),
            1,
            "one real Overkill in the graveyard — the copy ceased"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn cerberus_triple_copies_twice() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cerberus = put(&mut g, &set, "Summon: G.F. Cerberus", PlayerId::P0);
        for _ in 0..4 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        let esper_id = set.db.find_by_name("Retrieve the Esper").unwrap();
        let spell = g.create_object(
            esper_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        // Chapter III: Triple.
        mtg_core::rules::queue_trigger(&mut g, cerberus, TriggerKind::Chapter, Some(3));
        resolve_stack(&mut g);
        assert_eq!(g.zone(ZoneKind::Command, PlayerId::P0).len(), 1, "watcher armed");
        g.set_priority(PlayerId::P0);
        g.set_passes(0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        let robots = count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Robot");
        assert_eq!(robots, 3, "the original plus two copies");
        g.assert_hash_consistent();
    }

    #[test]
    fn fenrir_grows_the_next_summon() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let fenrir = put(&mut g, &set, "Summon: Fenrir", PlayerId::P0);
        for _ in 0..4 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let spell =
            g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        mtg_core::rules::queue_trigger(&mut g, fenrir, TriggerKind::Chapter, Some(2));
        resolve_stack(&mut g);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);

        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .unwrap_or_else(|| panic!("castable; step={:?} prio={:?} passes={} acts={:?}",
                g.step, g.priority, g.consecutive_passes, legal_actions(&g, &c)))
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(spell));
        assert_eq!(g.objects.plus_counters[spell.idx()], 1, "entered with an extra counter");
        g.assert_hash_consistent();
    }

    #[test]
    fn brynhildr_chains_and_hastens() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let fuel = lib_card(&mut g, &set, "Forest", PlayerId::P0);
        for _ in 0..4 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let bryn = enter(&mut g, &set, "Summon: Brynhildr", PlayerId::P0);
        resolve_stack(&mut g); // chapter I: Chain
        assert_eq!(g.zone_of(fuel), ZoneKind::Exile, "the top card is chained away");
        assert_eq!(g.objects.attached_to[fuel.idx()], bryn, "tracked to the saga");
        assert_ne!(
            g.objects.turn_marks[fuel.idx()] & mtg_core::rules::MARK_PLAYABLE_EXILE,
            0,
            "and playable this turn"
        );

        // Chapter II: Gestalt Mode hastens the next summon.
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let spell =
            g.create_object(toad_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        mtg_core::rules::queue_trigger(&mut g, bryn, TriggerKind::Chapter, Some(2));
        resolve_stack(&mut g);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(spell));
        assert!(
            mtg_core::rules::derived_keywords(&g, spell).has(Keywords::HASTE),
            "Gestalt Mode grants haste as it enters"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn shambling_cieth_claws_back_for_b() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cieth_id = set.db.find_by_name("Shambling Cie'th").unwrap();
        let cieth = g.create_object(
            cieth_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        for _ in 0..4 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        let swamp = put(&mut g, &set, "Swamp", PlayerId::P0);
        let esper_id = set.db.find_by_name("Retrieve the Esper").unwrap();
        let spell = g.create_object(
            esper_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == spell && !payment.taps.iter().any(|(o, _)| *o == swamp)))
            .expect("castable without touching the Swamp")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack_until_choice(&mut g);
        let pay = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("paying {B} is offered")
            .clone();
        apply_action(&mut g, &pay);
        resolve_stack(&mut g);
        assert!(g.hand(PlayerId::P0).contains(&cieth), "clawed back to hand");
        assert!(g.has_flag(swamp, mtg_core::state::ObjFlags::TAPPED), "the Swamp paid for it");
        g.assert_hash_consistent();
    }

    #[test]
    fn gogo_mimics_an_ability_twice_with_new_targets() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let gogo = put(&mut g, &set, "Gogo, Master of Mimicry", PlayerId::P0);
        let pot = put(&mut g, &set, "Magic Pot", PlayerId::P0);
        for _ in 0..6 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        let toad_id = set.db.find_by_name("Gigantoad").unwrap();
        let c1 = g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1), false);
        let c2 = g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1), false);
        let c3 = g.create_object(toad_id, PlayerId::P1, ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1), false);

        // Aim the Pot at the first corpse.
        let c = ConstraintSet::new();
        let dig = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == pot && targets.as_slice() == [Target::Object(c1)]))
            .expect("Magic Pot activation offered")
            .clone();
        apply_action(&mut g, &dig);

        // Mimic it twice; X can't be 0.
        let actions = legal_actions(&g, &c);
        assert!(
            !actions.iter().any(|a| matches!(a, Action::ActivateAbility { source, x: 0, .. }
                if *source == gogo)),
            "X can't be 0"
        );
        let mimic = actions
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, x: 2, .. } if *source == gogo))
            .expect("X = 2 affordable with four open Islands")
            .clone();
        apply_action(&mut g, &mimic);
        resolve_stack_until_choice(&mut g);
        // The three corpses are identical cards, but the one the original
        // targets is its own equivalence class: spreading is distinct from
        // stacking. The untargeted pair collapses to one representative.
        choose(&mut g, c2); // first copy retargeted to an untargeted corpse
        choose(&mut g, c3); // c3 is now the remaining untargeted class
        resolve_stack(&mut g);

        assert_eq!(g.zone_of(c1), ZoneKind::Exile, "the original ate its corpse");
        assert_eq!(g.zone_of(c2), ZoneKind::Exile, "copy one ate its own");
        assert_eq!(g.zone_of(c3), ZoneKind::Exile, "copy two as well");
        g.assert_hash_consistent();
    }

    #[test]
    fn firion_loans_a_discounted_copy_until_upkeep() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        // Libraries so the upkeep crossing does not deck anyone.
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        put(&mut g, &set, "Firion, Wild Rose Warrior", PlayerId::P0);
        // Nonlegendary, so the copy dodges the legend rule. Its Job select
        // ETB fires too — the copy is a full copy.
        let real = enter(&mut g, &set, "Monk's Fist", PlayerId::P0);
        resolve_stack(&mut g);

        let token = g
            .battlefield()
            .iter()
            .copied()
            .find(|&o| {
                g.card(o).name == "Monk's Fist" && g.has_flag(o, mtg_core::state::ObjFlags::TOKEN)
            })
            .expect("Firion made a loaner copy");
        let b = set.behaviors.get(g.card(token).behavior).unwrap();
        assert_eq!(
            b.abilities(&g, token)[0].mana.generic,
            0,
            "equip {{2}} discounted to {{0}} on the loaner"
        );
        assert_eq!(b.abilities(&g, real)[0].mana.generic, 2, "the real one unchanged");

        // The bearer rushes while equipped (Firion's static).
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.set_attached_to(token, bearer);
        assert!(
            mtg_core::rules::derived_keywords(&g, bearer).has(Keywords::HASTE),
            "equipped creatures you control have haste"
        );

        // Next upkeep repossesses the loaner.
        pass_turn(&mut g);
        settle(&mut g);
        assert!(!g.on_battlefield(token), "sacrificed at the next upkeep");
        assert!(g.on_battlefield(real), "the original stays");
        g.assert_hash_consistent();
    }

    #[test]
    fn sleep_magic_tucks_a_creature_in() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        put(&mut g, &set, "Island", PlayerId::P0);
        let id = set.db.find_by_name("Sleep Magic").unwrap();
        let aura =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == aura && targets.as_slice() == [Target::Object(toad)]))
            .expect("the Aura targets on cast")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(aura), "resolved onto the battlefield");
        assert_eq!(g.objects.attached_to[aura.idx()], toad, "attached to its subject");
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "tucked in");

        // The toad's controller's untap step comes and goes; it stays tapped.
        pass_turn(&mut g);
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::TAPPED), "doesn't untap");

        // Disturb the sleeper: the Aura breaks.
        mtg_core::state::Game::add_damage(&mut g, toad, 1);
        mtg_core::rules::on_damage_dealt(&mut g, toad);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(aura), "sacrificed when the sleeper took damage");
        assert_eq!(g.zone_of(aura), ZoneKind::Graveyard);
        g.assert_hash_consistent();
    }

    #[test]
    fn sanctum_locks_an_artifact_down() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let treasure = put(&mut g, &set, "Treasure", PlayerId::P1);
        for _ in 0..3 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        let id = set.db.find_by_name("Stuck in Summoner's Sanctum").unwrap();
        let aura =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == aura && targets.as_slice() == [Target::Object(treasure)]))
            .expect("enchant artifact or creature covers a Treasure")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(g.objects.attached_to[aura.idx()], treasure);
        assert!(g.has_flag(treasure, mtg_core::state::ObjFlags::TAPPED), "tapped on arrival");
        assert!(
            mtg_core::rules::abilities_locked(&g, treasure),
            "its activated abilities can't be activated"
        );
        // The orphan SBA respects the wider enchant clause: an artifact
        // subject is legal, so the Aura stays.
        mtg_core::rules::state_based_actions(&mut g);
        assert!(g.on_battlefield(aura), "artifact subjects are legal for this Aura");
        g.assert_hash_consistent();
    }

    #[test]
    fn shoopuf_becomes_a_beast_for_good() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let shoopuf = put(&mut g, &set, "Ride the Shoopuf", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        enter(&mut g, &set, "Forest", PlayerId::P0);
        resolve_stack(&mut g); // landfall: the only legal target auto-fills
        assert_eq!(g.objects.plus_counters[toad.idx()], 1, "landfall fed the toad");

        for _ in 0..7 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let ride = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == shoopuf))
            .unwrap_or_else(|| panic!("seven mana to ride; step={:?} active={:?} prio={:?} shoopuf_zone={:?} acts={:?}",
                g.step, g.active, g.priority, g.zone_of(shoopuf), legal_actions(&g, &c).len()))
            .clone();
        apply_action(&mut g, &ride);
        resolve_stack(&mut g);
        assert!(g.is_creature(shoopuf), "the enchantment is a creature now");
        assert_eq!(mtg_core::rules::derived_pt(&g, shoopuf), (7, 7));
        assert!(has_subtype(&g, shoopuf, "Beast"), "and a Beast");

        // No duration: it survives the turn ending.
        pass_turn(&mut g);
        assert!(g.is_creature(shoopuf), "still a Beast next turn");
        g.assert_hash_consistent();
    }

    #[test]
    fn quina_garnishes_every_token_event() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let quina = put(&mut g, &set, "Quina, Qu Gourmet", PlayerId::P0);
        put(&mut g, &set, "Chocobo Racetrack", PlayerId::P0);
        enter(&mut g, &set, "Forest", PlayerId::P0);
        resolve_stack(&mut g); // landfall Bird + Quina's Frog rider

        assert_eq!(count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Bird"), 1);
        assert_eq!(
            count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Frog"),
            1,
            "the token event came with a Frog on the side"
        );

        // And Frogs are food.
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Island", PlayerId::P0);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let eat = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == quina))
            .expect("the Frog is edible")
            .clone();
        apply_action(&mut g, &eat);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[quina.idx()], 1, "counter from the meal");
        assert_eq!(count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Frog"), 0);
        g.assert_hash_consistent();
    }

    #[test]
    fn adamantoise_takes_the_hit_keeps_the_scars_and_pays_out() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let ada = put(&mut g, &set, "Ancient Adamantoise", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let life = g.players[PlayerId::P0.idx()].life;

        // The opponent's Lion Heart bolts the toad: the shell takes it.
        let lion = enter(&mut g, &set, "Lion Heart", PlayerId::P1);
        settle(&mut g);
        let c = ConstraintSet::new();
        let bolt = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the toad is a target option")
            .clone();
        apply_action(&mut g, &bolt);
        resolve_stack(&mut g);
        assert_eq!(g.objects.damage[toad.idx()], 0, "the toad never felt it");
        assert_eq!(g.objects.damage[ada.idx()], 2, "the shell took it");
        assert_eq!(g.players[PlayerId::P0.idx()].life, life, "and the player too is covered");
        let _ = lion;

        // Cleanup does not heal it.
        pass_turn(&mut g);
        assert_eq!(g.objects.damage[ada.idx()], 2, "damage stays through cleanup");

        // Cracking the shell pays out ten tapped Treasures from exile.
        mtg_core::rules::destroy_permanent(&mut g, ada);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(ada), ZoneKind::Exile, "exiled by its own last words");
        let treasures = count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Treasure");
        assert_eq!(treasures, 10);
        g.assert_hash_consistent();
    }

    #[test]
    fn lightning_staggers_the_defender() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let lightning = put(&mut g, &set, "Lightning, Army of One", PlayerId::P0);
        // A playable land parks a decision: the driver stays in this turn.
        g.create_object(forest, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        mtg_core::rules::queue_trigger(
            &mut g,
            lightning,
            TriggerKind::CombatDamageToPlayer,
            Some(lightning.0),
        );
        resolve_stack(&mut g);
        assert!(g.players[PlayerId::P1.idx()].damage_doubled, "staggered");

        // A 2-damage bolt now hits for 4.
        let lion = enter(&mut g, &set, "Lion Heart", PlayerId::P0);
        settle(&mut g);
        let c = ConstraintSet::new();
        let bolt = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Player(PlayerId::P1)]))
            .expect("the face is a target option")
            .clone();
        apply_action(&mut g, &bolt);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, 16, "two became four");
        let _ = lion;

        // The stagger expires as its owner's next turn begins.
        pass_turn(&mut g); // P1's turn: still staggered through it
        assert!(g.players[PlayerId::P1.idx()].damage_doubled);
        pass_turn(&mut g); // P0's turn begins: expired
        assert!(!g.players[PlayerId::P1.idx()].damage_doubled, "until your next turn");
        g.assert_hash_consistent();
    }

    #[test]
    fn minstrel_wakes_towns_and_draws_a_crowd() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let minstrel = put(&mut g, &set, "The Wandering Minstrel", PlayerId::P0);
        // A Town enters — tapped by its own text, untapped by the song.
        let town = enter(&mut g, &set, "Gohn, Town of Ruin", PlayerId::P0);
        assert!(
            !g.has_flag(town, mtg_core::state::ObjFlags::TAPPED),
            "lands you control enter untapped"
        );
        for _ in 0..4 {
            enter(&mut g, &set, "Gohn, Town of Ruin", PlayerId::P0);
        }
        resolve_stack(&mut g);

        // Five towns: the ballad summons an Elemental at combat. A parked
        // land drop keeps the driver from rolling into the next combat's
        // natural trigger.
        let forest_id = set.db.find_by_name("Forest").unwrap();
        g.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        mtg_core::rules::queue_trigger(&mut g, minstrel, TriggerKind::BeginCombat, None);
        resolve_stack(&mut g);
        assert_eq!(count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Elemental"), 1);

        // The finale: others get +X/+X for five towns.
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        for name in ["Plains", "Island", "Swamp", "Mountain", "Forest", "Forest", "Forest", "Forest"] {
            put(&mut g, &set, name, PlayerId::P0);
        }
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let sing = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == minstrel))
            .expect("eight mana to sing")
            .clone();
        // The toad's own printed Town bonus is live too, so pin the delta.
        let before = mtg_core::rules::derived_pt(&g, toad);
        apply_action(&mut g, &sing);
        resolve_stack(&mut g);
        assert_eq!(
            mtg_core::rules::derived_pt(&g, toad),
            (before.0 + 5, before.1 + 5),
            "+5/+5 for five towns"
        );
        g.assert_hash_consistent();
    }


    #[test]
    fn ultima_ends_the_turn_and_the_triggers_with_it() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let food = put(&mut g, &set, "Food", PlayerId::P0);
        let rat = put(&mut g, &set, "Undercity Dire Rat", PlayerId::P1);
        for _ in 0..5 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let id = set.db.find_by_name("Ultima").unwrap();
        let spell =
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);

        assert!(!g.on_battlefield(toad) && !g.on_battlefield(food) && !g.on_battlefield(rat));
        assert_eq!(g.zone_of(spell), ZoneKind::Exile, "Ultima exiles itself with the stack");
        // The Rat's dies trigger was exiled with the turn (CR 728.1c).
        assert_eq!(
            count_of(&g, PlayerId::P1, |g, o| g.card(o).name == "Treasure"),
            0,
            "the Rat Tail trigger ceased instead of resolving"
        );
        assert!(g.turn >= 2, "the turn ended");
        g.assert_hash_consistent();
    }

    #[test]
    fn yshtola_blinks_and_doubles_the_hour() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        put(&mut g, &set, "Y'shtola Rhul", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.clear_flag(toad, mtg_core::state::ObjFlags::SUMMONING_SICK);

        // Drive to the end step: her trigger targets one of your creatures.
        settle(&mut g);
        let c = ConstraintSet::new();
        let mut fuel = 300;
        while g.end_steps_this_turn == 0 && fuel > 0 {
            let actions = legal_actions(&g, &c);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::OrderTriggers(_)))
                .or_else(|| actions.iter().find(|a| matches!(a, Action::PassPriority)))
                .cloned()
                .unwrap_or_else(|| actions[0].clone());
            apply_action(&mut g, &choice);
            mtg_core::rules::advance_to_decision(&mut g, &c);
            fuel -= 1;
        }
        // First end step: pick the toad to blink.
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the toad is a blink option")
            .clone();
        apply_action(&mut g, &pick);
        resolve_stack(&mut g);
        assert!(
            g.has_flag(toad, mtg_core::state::ObjFlags::SUMMONING_SICK),
            "blinked: a new arrival"
        );
        // The drive may already have entered the additional end step (her
        // second trigger parks it at a target choice); the proof of the
        // repeated hour is the end-step count reaching two below.
        settle(&mut g);
        let mut fuel = 100;
        while g.end_steps_this_turn < 2 && fuel > 0 {
            let actions = legal_actions(&g, &c);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::PassPriority))
                .cloned()
                .unwrap_or_else(|| actions[0].clone());
            apply_action(&mut g, &choice);
            mtg_core::rules::advance_to_decision(&mut g, &c);
            fuel -= 1;
        }
        assert_eq!(g.end_steps_this_turn, 2, "an additional end step happened");
        g.assert_hash_consistent();
    }

    #[test]
    fn genji_glove_buys_a_second_combat() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let glove = put(&mut g, &set, "Genji Glove", PlayerId::P0);
        g.set_attached_to(glove, bearer);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // parks blocks

        g.set_step(mtg_core::ids::Step::BeginCombat);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        mtg_core::rules::advance_to_decision(&mut g, &ConstraintSet::new());
        g.set_combats_this_turn(1); // entered combat through the real door
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        apply_action(&mut g, &Action::DeclareAttackers(vec![bearer]));
        resolve_stack(&mut g);
        assert!(
            !g.has_flag(bearer, mtg_core::state::ObjFlags::TAPPED),
            "the glove untapped its bearer"
        );
        assert!(
            mtg_core::rules::derived_keywords(&g, bearer).has(Keywords::DOUBLE_STRIKE),
            "and grants double strike"
        );
        assert_eq!(g.extra_combats, 1, "an additional combat phase is owed");
        g.assert_hash_consistent();
    }

    #[test]
    fn balthier_and_fran_buy_another_round() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let bf = put(&mut g, &set, "Balthier and Fran", PlayerId::P0);
        let regalia = put(&mut g, &set, "The Regalia", PlayerId::P0);
        for _ in 0..2 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // parks blocks

        // Their tuning: the Vehicle is +1/+1 with vigilance and reach.
        let kw = mtg_core::rules::derived_keywords(&g, regalia);
        assert!(kw.has(Keywords::VIGILANCE) && kw.has(Keywords::REACH));

        // Crew with the pirates themselves: the ride is marked.
        let c = ConstraintSet::new();
        let crew = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::Crew { vehicle, crew }
                if *vehicle == regalia && crew.as_slice() == [bf]))
            .expect("Balthier and Fran can crew it themselves")
            .clone();
        apply_action(&mut g, &crew);
        resolve_stack(&mut g);
        assert!(g.has_flag(regalia, mtg_core::state::ObjFlags::CREW_MARKED));

        g.set_step(mtg_core::ids::Step::BeginCombat);
        mtg_core::rules::advance_to_decision(&mut g, &c);
        g.set_combats_this_turn(1);
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![regalia]));
        resolve_stack_until_choice(&mut g);
        let pay = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("paying {1}{R}{G} is offered")
            .clone();
        apply_action(&mut g, &pay);
        resolve_stack(&mut g);
        assert_eq!(g.extra_combats, 1, "the party bought another round");
        g.assert_hash_consistent();
    }

    #[test]
    fn magitek_scythe_paints_a_target() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        g.clear_flag(toad, mtg_core::state::ObjFlags::SUMMONING_SICK);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);
        let scythe = enter(&mut g, &set, "Magitek Scythe", PlayerId::P0);
        settle(&mut g);
        let c = ConstraintSet::new();
        let attach = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the reflex test offers the toad")
            .clone();
        apply_action(&mut g, &attach);
        resolve_stack(&mut g);
        assert_eq!(g.objects.attached_to[scythe.idx()], toad, "attached on the spot");
        assert!(mtg_core::rules::derived_keywords(&g, toad).has(Keywords::FIRST_STRIKE));
        assert!(g.has_flag(toad, mtg_core::state::ObjFlags::MUST_BE_BLOCKED));

        // The defender may not decline: every offered declaration blocks it.
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        apply_action(&mut g, &Action::DeclareAttackers(vec![toad]));
        resolve_stack(&mut g);
        g.set_step(mtg_core::ids::Step::DeclareBlockers);
        g.set_priority(PlayerId::P1);
        let actions = legal_actions(&g, &c);
        assert!(
            !actions.iter().any(|a| matches!(a, Action::PassPriority)),
            "declining to block is not legal: {actions:?}"
        );
        assert!(
            actions.iter().all(|a| matches!(a, Action::DeclareBlockers(pairs)
                if pairs.iter().any(|(_, a)| *a == toad))),
            "every declaration blocks the marked attacker"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn masamune_demands_answers_and_rings_twice() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let rat = put(&mut g, &set, "Undercity Dire Rat", PlayerId::P0);
        let sword = put(&mut g, &set, "The Masamune", PlayerId::P0);
        g.set_attached_to(sword, rat);

        // The statics wake only while attacking.
        assert!(!mtg_core::rules::must_be_blocked(&g, rat));
        g.add_flag(rat, mtg_core::state::ObjFlags::ATTACKING);
        assert!(mtg_core::rules::must_be_blocked(&g, rat));
        assert!(mtg_core::rules::derived_keywords(&g, rat).has(Keywords::FIRST_STRIKE));
        g.clear_flag(rat, mtg_core::state::ObjFlags::ATTACKING);

        // A death-fired trigger of the wielder rings an additional time.
        mtg_core::rules::destroy_permanent(&mut g, rat);
        resolve_stack(&mut g);
        assert_eq!(
            count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Treasure"),
            2,
            "the Rat Tail trigger fired twice"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn quistis_replays_from_any_graveyard() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let overkill_id = set.db.find_by_name("Overkill").unwrap();
        let spell = g.create_object(
            overkill_id,
            PlayerId::P1,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1),
            false,
        );
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        for _ in 0..3 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        enter(&mut g, &set, "Quistis Trepe", PlayerId::P0);
        settle(&mut g);
        let c = ConstraintSet::new();
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(spell)]))
            .expect("the buried Overkill is a target")
            .clone();
        apply_action(&mut g, &pick);
        resolve_stack_until_choice(&mut g);
        // Blue Magic: cast it — Islands pay {2}{B} because mana of any type
        // can be spent.
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("casting is offered")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        // The pick's index is opaque, so the victim may be either creature —
        // the pin is that the replayed removal resolved and killed one.
        let survivors = g.battlefield().iter().filter(|&&o| g.is_creature(o)).count();
        assert_eq!(survivors, 1, "the replayed removal resolved");
        let _ = toad;
        assert_eq!(g.zone_of(spell), ZoneKind::Exile, "and was exiled, not re-buried");
        assert_eq!(g.controller(spell), PlayerId::P0, "cast under her keeper's control");
        g.assert_hash_consistent();
    }

    #[test]
    fn seifer_fire_cross_replays_for_free() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let seifer = put(&mut g, &set, "Seifer Almasy", PlayerId::P0);
        let overkill_id = set.db.find_by_name("Overkill").unwrap();
        let spell = g.create_object(
            overkill_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        // No lands at all: the cast is free.
        mtg_core::rules::queue_trigger(
            &mut g,
            seifer,
            TriggerKind::CombatDamageToPlayer,
            Some(seifer.0),
        );
        settle(&mut g);
        let c = ConstraintSet::new();
        let pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(spell)]))
            .expect("the graveyard Overkill is a target")
            .clone();
        apply_action(&mut g, &pick);
        resolve_stack_until_choice(&mut g);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("the free cast is offered")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        let survivors = g.battlefield().iter().filter(|&&o| g.is_creature(o)).count();
        assert_eq!(survivors, 1, "Fire Cross burned one down for free");
        let _ = toad;
        assert_eq!(g.zone_of(spell), ZoneKind::Exile);
        g.assert_hash_consistent();
    }

    #[test]
    fn vaan_steals_casts_and_emboldens_the_crew() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let vaan = put(&mut g, &set, "Vaan, Street Thief", PlayerId::P0);
        let loot = lib_card(&mut g, &set, "Gigantoad", PlayerId::P1);
        let forest_id = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..6 {
                g.create_object(forest_id, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        // Wait — the loot must stay on top of the victim's library.
        let loot2 = lib_card(&mut g, &set, "Gigantoad", PlayerId::P1);
        let _ = loot;
        let loot = loot2;
        // A parked land drop keeps the driver inside the turn.
        g.create_object(forest_id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false);
        for _ in 0..4 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        mtg_core::rules::queue_trigger(
            &mut g,
            vaan,
            TriggerKind::CombatDamageToPlayer,
            Some(vaan.0),
        );
        resolve_stack_until_choice(&mut g);
        assert_eq!(g.zone_of(loot), ZoneKind::Exile, "the top card is lifted");
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("casting the stolen card is offered")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(loot), "the stolen summon resolved");
        assert_eq!(g.controller(loot), PlayerId::P0, "under the thief's control");
        assert_eq!(g.objects.owner[loot.idx()], PlayerId::P1, "still owned by its victim");
        assert_eq!(
            g.objects.plus_counters[vaan.idx()],
            1,
            "casting what you don't own emboldens the crew"
        );

        // Fencing instead: decline and take the Treasure.
        lib_card(&mut g, &set, "Forest", PlayerId::P1);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        mtg_core::rules::queue_trigger(
            &mut g,
            vaan,
            TriggerKind::CombatDamageToPlayer,
            Some(vaan.0),
        );
        resolve_stack_until_choice(&mut g);
        let decline = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Decline, .. }))
            .expect("fencing is always an option")
            .clone();
        apply_action(&mut g, &decline);
        resolve_stack(&mut g);
        assert_eq!(
            count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Treasure"),
            1,
            "declined loot fences for a Treasure"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn buster_sword_swings_free_spells_from_hand() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let bearer = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let sword = put(&mut g, &set, "Buster Sword", PlayerId::P0);
        g.set_attached_to(sword, bearer);
        let guard_id = set.db.find_by_name("Dwarven Castle Guard").unwrap();
        let freebie = g.create_object(
            guard_id,
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );

        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        apply_action(&mut g, &Action::DeclareAttackers(vec![bearer]));
        resolve_stack_until_choice(&mut g);
        // 7 combat damage dealt: the budget covers the two-mana Guard.
        assert_eq!(g.players[PlayerId::P1.idx()].life, 13, "4 + 3 from the sword");
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(_), .. }))
            .expect("the free cast is offered")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(freebie), "cast for free off the sword's swing");
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "and the draw stayed in hand");
        g.assert_hash_consistent();
    }

    #[test]
    fn reno_and_rude_fence_the_loot() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let duo = put(&mut g, &set, "Reno and Rude", PlayerId::P0);
        let fodder = put(&mut g, &set, "Food", PlayerId::P0);
        let loot = lib_card(&mut g, &set, "Gigantoad", PlayerId::P1);
        for _ in 0..4 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        mtg_core::rules::queue_trigger(
            &mut g,
            duo,
            TriggerKind::CombatDamageToPlayer,
            Some(duo.0),
        );
        resolve_stack_until_choice(&mut g);
        assert_eq!(g.zone_of(loot), ZoneKind::Exile);
        choose(&mut g, fodder); // sacrifice the Food to fence it
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(fodder), "the fence took its cut");

        // Playable this turn, and Islands pay the toad's {3}{G}.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == loot))
            .expect("the fenced card is castable with any color")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(loot), "played off the grant");
        g.assert_hash_consistent();
    }

    #[test]
    fn triple_triad_antes_both_tops() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let triad = put(&mut g, &set, "Triple Triad", PlayerId::P0);
        let mine = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0); // mv 4
        let theirs = lib_card(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // mv 2
        mtg_core::rules::queue_trigger(&mut g, triad, TriggerKind::Upkeep, None);
        resolve_stack(&mut g);

        assert_eq!(g.zone_of(mine), ZoneKind::Exile);
        assert_eq!(g.zone_of(theirs), ZoneKind::Exile);
        // Both free: yours always, theirs because 2 < 4.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let acts = legal_actions(&g, &c);
        let mine_cast = acts
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == mine && payment.taps.is_empty()))
            .expect("your ante plays for free")
            .clone();
        assert!(
            acts.iter().any(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == theirs && payment.taps.is_empty())),
            "the outranked ante plays for free too"
        );
        apply_action(&mut g, &mine_cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(mine));
        g.assert_hash_consistent();
    }

    #[test]
    fn clives_hideaway_unlocks_for_a_court_of_legends() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for _ in 0..3 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let prize = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0); // top
        let land = enter(&mut g, &set, "Clive's Hideaway", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, prize);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(prize), ZoneKind::Exile, "hidden away");
        assert_eq!(g.objects.attached_to[prize.idx()], land, "keyed to the land");

        // Three legends: the vault stays shut.
        for name in ["Tidus, Blitzball Star", "Locke Cole", "Seymour Flux"] {
            put(&mut g, &set, name, PlayerId::P0);
        }
        let plains = put(&mut g, &set, "Plains", PlayerId::P0);
        let island = put(&mut g, &set, "Island", PlayerId::P0);
        let c = ConstraintSet::new();
        let open = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == land))
            .expect("the vault can be tried")
            .clone();
        apply_action(&mut g, &open);
        resolve_stack(&mut g);
        assert_eq!(
            g.objects.turn_marks[prize.idx()] & mtg_core::rules::MARK_PLAYABLE_EXILE,
            0,
            "three legends are not enough"
        );

        // A fourth legend opens it, free of charge.
        put(&mut g, &set, "Aerith Gainsborough", PlayerId::P0);
        mtg_core::rules::untap(&mut g, land);
        mtg_core::rules::untap(&mut g, plains);
        mtg_core::rules::untap(&mut g, island);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let open = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == land))
            .expect("try again")
            .clone();
        apply_action(&mut g, &open);
        resolve_stack(&mut g);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == prize && payment.taps.is_empty()))
            .expect("the prize plays for free")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(prize));
        g.assert_hash_consistent();
    }

    #[test]
    fn security_sergeant_impounds_until_she_leaves() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let lightning = put(&mut g, &set, "Lightning, Security Sergeant", PlayerId::P0);
        let seized = lib_card(&mut g, &set, "Gigantoad", PlayerId::P0);
        for _ in 0..4 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        mtg_core::rules::queue_trigger(
            &mut g,
            lightning,
            TriggerKind::CombatDamageToPlayer,
            Some(lightning.0),
        );
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(seized), ZoneKind::Exile);
        assert_eq!(g.objects.attached_to[seized.idx()], lightning);

        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == seized))
            .expect("playable while she stands guard")
            .clone();

        // She leaves: the permission goes with her.
        mtg_core::rules::destroy_permanent(&mut g, lightning);
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, .. } if *card == seized)),
            "no Lightning, no release"
        );
        let _ = cast;
        g.assert_hash_consistent();
    }

    #[test]
    fn kain_defects_and_pays_out() {
        let set = fin();
        let mut g = game(&set);
        let forest = set.db.find_by_name("Forest").unwrap();
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                g.create_object(forest, p, ZoneKey::new(ZoneKind::Library, p), false);
            }
        }
        let kain = put(&mut g, &set, "Kain, Traitorous Dragoon", PlayerId::P0);
        put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1); // parks blocks
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        assert!(
            mtg_core::rules::derived_keywords(&g, kain).has(Keywords::FLYING),
            "Jump: flying on your own turn"
        );
        g.set_active(PlayerId::P1);
        assert!(
            !mtg_core::rules::derived_keywords(&g, kain).has(Keywords::FLYING),
            "grounded on theirs"
        );
        g.set_active(PlayerId::P0);

        // He connects for 2 (he's a 2/4): defects, and pays out 2 cards,
        // 2 Treasures, 2 life.
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        apply_action(&mut g, &Action::DeclareAttackers(vec![kain]));
        // Drive combat through the damage step and his trigger.
        let c = ConstraintSet::new();
        let mut fuel = 200;
        while g.step != mtg_core::ids::Step::PostCombatMain && fuel > 0 && !g.is_game_over() {
            if !mtg_core::rules::advance_to_decision(&mut g, &c) {
                break;
            }
            let actions = legal_actions(&g, &c);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::PassPriority))
                .cloned()
                .unwrap_or_else(|| actions[0].clone());
            apply_action(&mut g, &choice);
            fuel -= 1;
        }
        assert_eq!(g.controller(kain), PlayerId::P1, "he serves whoever he strikes");
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "two cards — he hits for 2");
        assert_eq!(
            count_of(&g, PlayerId::P0, |g, o| g.card(o).name == "Treasure"),
            2,
            "two Treasures"
        );
        assert_eq!(g.players[PlayerId::P0.idx()].life, 18, "two life lost");
        assert_eq!(g.players[PlayerId::P1.idx()].life, 18, "after taking two");
        g.assert_hash_consistent();
    }

    #[test]
    fn freya_funds_only_the_armory() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let freya = put(&mut g, &set, "Freya Crescent", PlayerId::P0);
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let sword = g.create_object(
            set.db.find_by_name("Coral Sword").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let bolt = g.create_object(
            set.db.find_by_name("Thunder Magic").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let acts = legal_actions(&g, &c);
        let cast = acts
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == sword && payment.sources().any(|s| s == freya)))
            .expect("her {R} buys an Equipment spell")
            .clone();
        assert!(
            !acts.iter().any(|a| matches!(a, Action::CastSpell { card, .. } if *card == bolt)),
            "the same {{R}} cannot fund Thunder Magic"
        );
        apply_action(&mut g, &cast);
        resolve_stack(&mut g); // ETB attach auto-targets Freya, the only creature
        assert!(g.on_battlefield(sword));

        // And it pays for equip activations, nothing else.
        mtg_core::rules::untap(&mut g, freya);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let equip = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, payment, .. }
                if *source == sword && payment.sources().any(|s| s == freya)))
            .expect("her {R} pays Equip {1}")
            .clone();
        apply_action(&mut g, &equip);
        resolve_stack(&mut g);
        assert_eq!(g.objects.attached_to[sword.idx()], freya);
        g.assert_hash_consistent();
    }

    #[test]
    fn cargo_ship_hold_pays_for_artifacts_only() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ship = put(&mut g, &set, "Cargo Ship", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Gigantoad", PlayerId::P0); // target fodder
        let elixir = g.create_object(
            set.db.find_by_name("Elixir").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let act = g.create_object(
            set.db.find_by_name("Galuf's Final Act").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let acts = legal_actions(&g, &c);
        let cast = acts
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == elixir && payment.sources().any(|s| s == ship)))
            .expect("the hold's {C} pays for an artifact spell")
            .clone();
        // Forest + hold would cover {1}{G}, but the rider says artifacts only.
        assert!(
            !acts.iter().any(|a| matches!(a, Action::CastSpell { card, .. } if *card == act)),
            "restricted {{C}} cannot help cast an instant"
        );
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(elixir));
        assert!(g.has_flag(ship, mtg_core::state::ObjFlags::TAPPED));
        g.assert_hash_consistent();
    }

    #[test]
    fn realm_reborn_grants_rainbow_taps_to_others() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        put(&mut g, &set, "A Realm Reborn", PlayerId::P0);
        let cactuar = g.create_object(
            set.db.find_by_name("Cactuar").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        assert!(
            !legal_actions(&g, &c)
                .iter()
                .any(|a| matches!(a, Action::CastSpell { card, .. } if *card == cactuar)),
            "the grant is to OTHER permanents — alone it makes nothing"
        );

        // Any permanent will do: a mana-less artifact taps for {G}.
        let elixir = put(&mut g, &set, "Elixir", PlayerId::P0);
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == cactuar
                    && payment.taps.iter().any(|(s, col)| *s == elixir && *col == Some(Color::Green))))
            .expect("the granted tap makes {G}")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(cactuar));
        assert!(g.has_flag(elixir, mtg_core::state::ObjFlags::TAPPED));
        g.assert_hash_consistent();
    }

    #[test]
    fn matoya_draws_on_every_surveil() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        put(&mut g, &set, "Matoya, Archon Elder", PlayerId::P0);
        let pandora = put(&mut g, &set, "Lunatic Pandora", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        for _ in 0..4 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let c = ConstraintSet::new();
        let surveil = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, index: 0, .. } if *source == pandora))
            .expect("surveil on tap")
            .clone();
        apply_action(&mut g, &surveil);
        resolve_stack_until_choice(&mut g);
        let keep = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("keep-on-top pick")
            .clone();
        apply_action(&mut g, &keep);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "Matoya converts the surveil into a card");
        g.assert_hash_consistent();
    }

    #[test]
    fn zodiark_takes_his_tithe_and_grows() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let my_cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Cactuar", PlayerId::P1);
        }
        // A parked land drop keeps the driver from rolling into the next
        // turn once the last trigger resolves.
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let zodiark = enter(&mut g, &set, "Zodiark, Umbral God", PlayerId::P0);
        // Half of my two (rounded down: one), half of their three (one).
        resolve_stack_until_choice(&mut g);
        choose(&mut g, toad);
        resolve_stack_until_choice(&mut g);
        let their_pick = legal_actions(&g, &ConstraintSet::new())
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
            .expect("the opponent owes a creature")
            .clone();
        apply_action(&mut g, &their_pick);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(toad), ZoneKind::Graveyard);
        assert!(g.on_battlefield(my_cactuar), "only half, rounded down");
        assert_eq!(g.creatures_of(PlayerId::P0).count(), 2, "Zodiark + Cactuar remain");
        assert_eq!(g.creatures_of(PlayerId::P1).count(), 2);
        // Both edict sacrifices were "a player sacrifices another creature".
        assert_eq!(g.objects.plus_counters[zodiark.idx()], 2);
        g.assert_hash_consistent();
    }

    #[test]
    fn gaius_edict_hits_each_player() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let mine = put(&mut g, &set, "Cactuar", PlayerId::P0);
        let theirs = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        let gaius = enter(&mut g, &set, "Gaius van Baelsar", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        // Mode 1: each player sacrifices a nontoken creature. Gaius himself
        // is a legal pick for his controller; the test gives the cheaper coin.
        let c = ConstraintSet::new();
        let mode = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("nontoken mode")
            .clone();
        apply_action(&mut g, &mode);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, mine);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, theirs);
        resolve_stack(&mut g);
        assert!(!g.on_battlefield(mine));
        assert!(!g.on_battlefield(theirs));
        assert!(g.on_battlefield(gaius), "he keeps his own head");
        g.assert_hash_consistent();
    }

    #[test]
    fn prishe_tutors_a_town_and_pins_a_counter() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        lib_card(&mut g, &set, "Forest", PlayerId::P0);
        let town = lib_card(&mut g, &set, "Treno, Dark City", PlayerId::P0);
        let spell = g.create_object(
            set.db.find_by_name("Prishe's Wanderings").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, town);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(town), "Towns are fair game");
        assert!(g.has_flag(town, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(
            g.objects.plus_counters[cactuar.idx()],
            1,
            "the reflexive search reward lands"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn white_auracite_jails_until_it_leaves() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        // A parked land drop and stocked libraries keep the driver from
        // rolling into the next turn after the trigger resolves.
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let auracite = enter(&mut g, &set, "White Auracite", PlayerId::P0);
        resolve_stack(&mut g); // the ETB auto-targets the only candidate
        assert_eq!(g.zone_of(toad), ZoneKind::Exile, "jailed");
        assert_eq!(g.objects.attached_to[toad.idx()], auracite);

        // The crystal shatters: the prisoner walks, back under its owner.
        mtg_core::rules::destroy_permanent(&mut g, auracite);
        mtg_core::rules::state_based_actions(&mut g);
        assert!(g.on_battlefield(toad), "released on the crystal's exit");
        assert_eq!(g.controller(toad), PlayerId::P1);
        resolve_stack(&mut g); // its re-entry triggers, if any
        g.assert_hash_consistent();
    }

    #[test]
    fn xatm092_crawls_back_for_eight() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let xatm = g.create_object(
            set.db.find_by_name("Relentless X-ATM092").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        for _ in 0..8 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        let c = ConstraintSet::new();
        let ret = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == xatm))
            .expect("{8} from the graveyard")
            .clone();
        apply_action(&mut g, &ret);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(xatm));
        assert!(g.has_flag(xatm, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(mtg_core::rules::min_blockers(&g, xatm), 3, "three-blocker floor");

        // The finality counter: a later death is an exile.
        mtg_core::rules::destroy_permanent(&mut g, xatm);
        assert_eq!(g.zone_of(xatm), ZoneKind::Exile, "finality: exiled, not buried");
        g.assert_hash_consistent();
    }

    #[test]
    fn crossroads_village_taps_for_the_chosen_color() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // (enters-tapped is data, exercised by the land-drop path in the
        // Town cycle test; enter() bypasses it.)
        let village = enter(&mut g, &set, "Crossroads Village", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let black = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(2), .. }))
            .expect("five colors on offer")
            .clone();
        apply_action(&mut g, &black);
        resolve_stack(&mut g);
        mtg_core::rules::untap(&mut g, village);
        let opts = mtg_core::movegen::mana_options(&g, PlayerId::P0);
        assert!(
            opts.iter().any(|m| m.source == village
                && m.produces == mtg_core::mana::ColorSet::of(Color::Black)),
            "taps for the chosen color"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn qutrub_kills_the_bloodied_or_raids_a_yard() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.set_damage(toad, 2);
        let q1 = enter(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let kill_mode = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("a bloodied creature unlocks mode one")
            .clone();
        apply_action(&mut g, &kill_mode);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, toad);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(toad), ZoneKind::Graveyard, "finished off");
        let _ = q1;

        // A second forayer raids the graveyard the toad just fell into.
        let junk = g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P1,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P1),
            false,
        );
        enter(&mut g, &set, "Qutrub Forayer", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        let raid_mode = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("yard mode")
            .clone();
        apply_action(&mut g, &raid_mode);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, toad);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, junk);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(toad), ZoneKind::Exile);
        assert_eq!(g.zone_of(junk), ZoneKind::Exile, "two cards, one yard");
        g.assert_hash_consistent();
    }

    #[test]
    fn cloud_fights_armed_and_equips_cheap() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cloud = put(&mut g, &set, "Cloud, Planet's Champion", PlayerId::P0);
        put(&mut g, &set, "Cactuar", PlayerId::P0);
        let blade = put(&mut g, &set, "Excalibur II", PlayerId::P0); // Equip {3}
        put(&mut g, &set, "Forest", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // One Forest: {3} is unpayable, {3}-{2} reaches Cloud alone.
        let c = ConstraintSet::new();
        let acts = legal_actions(&g, &c);
        let equip = acts
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == blade && targets.first() == Some(&Target::Object(cloud))))
            .expect("subsidized fitting reaches Cloud")
            .clone();
        assert!(
            !acts.iter().any(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == blade && targets.first() != Some(&Target::Object(cloud)))),
            "full price elsewhere is out of reach"
        );
        // Unarmed, he is a plain 4/4 even on his own turn.
        assert!(
            !mtg_core::rules::derived_keywords(&g, cloud).has(Keywords::DOUBLE_STRIKE),
            "no blade, no flurry"
        );
        apply_action(&mut g, &equip);
        resolve_stack(&mut g);
        assert_eq!(g.objects.attached_to[blade.idx()], cloud);
        let kw = mtg_core::rules::derived_keywords(&g, cloud);
        assert!(kw.has(Keywords::DOUBLE_STRIKE) && kw.has(Keywords::INDESTRUCTIBLE));
        g.set_active(PlayerId::P1);
        assert!(
            !mtg_core::rules::derived_keywords(&g, cloud).has(Keywords::INDESTRUCTIBLE),
            "the champion stands down on the defensive"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn torgal_rewards_the_first_human_of_the_turn() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        put(&mut g, &set, "Torgal, A Fine Hound", PlayerId::P0); // a Wolf: pack of one
        put(&mut g, &set, "Forest", PlayerId::P0);
        for _ in 0..4 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        let hand = |g: &mut Game, name: &str| {
            let id = set.db.find_by_name(name).unwrap();
            g.create_object(id, PlayerId::P0, ZoneKey::new(ZoneKind::Hand, PlayerId::P0), false)
        };
        let cactuar = hand(&mut g, "Cactuar");
        let zack = hand(&mut g, "Zack Fair");
        let snow = hand(&mut g, "Snow Villiers");
        let c = ConstraintSet::new();
        let cast_it = |g: &mut Game, card: ObjId| {
            let a = legal_actions(g, &c)
                .iter()
                .find(|a| matches!(a, Action::CastSpell { card: x, .. } if *x == card))
                .expect("castable")
                .clone();
            apply_action(g, &a);
            resolve_stack(g);
            g.set_priority(PlayerId::P0);
            g.set_passes(0);
        };
        // A non-Human first: no bonus, and the once-a-turn mark survives.
        cast_it(&mut g, cactuar);
        assert_eq!(g.objects.plus_counters[cactuar.idx()], 0);
        // The first Human: his own entry counter plus one for the pack.
        cast_it(&mut g, zack);
        assert_eq!(g.objects.plus_counters[zack.idx()], 2, "1 printed + 1 for Torgal");
        // The second Human the same turn goes unrewarded.
        cast_it(&mut g, snow);
        assert_eq!(g.objects.plus_counters[snow.idx()], 0);
        g.assert_hash_consistent();
    }

    #[test]
    fn jenova_seeds_a_mutant_and_reaps_the_cards() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let jenova = put(&mut g, &set, "Jenova, Ancient Calamity", PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        mtg_core::rules::queue_trigger(&mut g, jenova, TriggerKind::BeginCombat, None);
        settle(&mut g);
        let c = ConstraintSet::new();
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(cactuar)]))
            .expect("the seed can aim at the Cactuar, never at Jenova herself")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[cactuar.idx()], 1, "counters equal her power");
        assert!(
            mtg_core::rules::has_subtype_derived(&g, cactuar, "Mutant"),
            "made a Mutant, in addition"
        );

        // The Mutant dies on your turn: 3/3 + 1 counter = 4 cards.
        mtg_core::rules::destroy_permanent(&mut g, cactuar);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 5, "4 drawn + the parked land");
        g.assert_hash_consistent();
    }

    #[test]
    fn planisphere_counts_spells_and_third_draws() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        put(&mut g, &set, "Forest", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let chart = enter(&mut g, &set, "Astrologian's Planisphere", PlayerId::P0);
        resolve_stack(&mut g); // Job select: Hero token, attached
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let hero = g.objects.attached_to[chart.idx()];
        assert!(hero.is_some() && g.on_battlefield(hero), "the chart found a wielder");
        assert!(
            mtg_core::rules::has_subtype_derived(&g, hero, "Wizard"),
            "the wielder turns Wizard"
        );

        // A noncreature spell: one star.
        let elixir = g.create_object(
            set.db.find_by_name("Elixir").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == elixir))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[hero.idx()], 1);

        // The third draw of the turn: another star, exactly once.
        for _ in 0..4 {
            mtg_core::rules::draw_card(&mut g, PlayerId::P0);
        }
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[hero.idx()], 2, "third draw only");
        g.assert_hash_consistent();
    }

    #[test]
    fn pupu_beams_lands_and_reads_the_census() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ufo = put(&mut g, &set, "PuPu UFO", PlayerId::P0);
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // Two hand lands: one to beam down, one parked to stop the driver.
        let land = g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for _ in 0..3 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        put(&mut g, &set, "Treno, Dark City", PlayerId::P0);
        put(&mut g, &set, "Crossroads Village", PlayerId::P0); // second Town
        let c = ConstraintSet::new();
        let beam = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, index: 0, .. } if *source == ufo))
            .expect("the beam")
            .clone();
        apply_action(&mut g, &beam);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, land);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(land), "beamed down");

        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let dial = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, index: 1, .. } if *source == ufo))
            .expect("the power dial")
            .clone();
        apply_action(&mut g, &dial);
        resolve_stack(&mut g);
        assert_eq!(
            mtg_core::rules::derived_pt(&g, ufo).0,
            2,
            "base power reads the Town census"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn zack_passes_the_torch() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let zack = enter(&mut g, &set, "Zack Fair", PlayerId::P0);
        resolve_stack(&mut g); // his entry counter
        assert_eq!(g.objects.plus_counters[zack.idx()], 1);
        mtg_core::rules::put_plus_counters(&mut g, zack, 1); // a second, for drama
        let blade = put(&mut g, &set, "Excalibur II", PlayerId::P0);
        g.set_attached_to(blade, zack);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let torch = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == zack && targets.as_slice() == [Target::Object(cactuar)]))
            .expect("the last act")
            .clone();
        apply_action(&mut g, &torch);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(zack), ZoneKind::Graveyard);
        assert_eq!(g.objects.plus_counters[cactuar.idx()], 2, "his counters, passed on");
        assert_eq!(g.objects.attached_to[blade.idx()], cactuar, "his blade, passed on");
        assert!(
            mtg_core::rules::derived_keywords(&g, cactuar).has(Keywords::INDESTRUCTIBLE),
            "and a shield until end of turn"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn galufs_final_act_passes_power_on() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        put(&mut g, &set, "Forest", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let spell = g.create_object(
            set.db.find_by_name("Galuf's Final Act").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(cactuar)]))
            .expect("castable at the Cactuar")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(mtg_core::rules::derived_pt(&g, cactuar).0, 4, "+1/+0");

        // He falls this turn: his 4 power lands on the toad.
        mtg_core::rules::destroy_permanent(&mut g, cactuar);
        settle(&mut g);
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the parting gift picks a bearer")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[toad.idx()], 4, "power at death, as counters");
        g.assert_hash_consistent();
    }

    #[test]
    fn eden_mills_and_ransoms_itself() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let eden = put(&mut g, &set, "Eden, Seat of the Sanctum", PlayerId::P0);
        for _ in 0..5 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        for _ in 0..4 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let toad = g.create_object(
            set.db.find_by_name("Gigantoad").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let act = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == eden))
            .expect("the archive")
            .clone();
        apply_action(&mut g, &act);
        resolve_stack_until_choice(&mut g);
        let sac = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("the option to give itself up")
            .clone();
        apply_action(&mut g, &sac);
        settle(&mut g);
        assert_eq!(g.zone_of(eden), ZoneKind::Graveyard, "sacrificed");
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the ransom can pick the toad, never Eden itself")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(toad), ZoneKind::Hand, "ransomed back");
        g.assert_hash_consistent();
    }

    #[test]
    fn rydia_loots_on_landfall_and_summons_sagas() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let rydia = put(&mut g, &set, "Rydia, Summoner of Mist", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..6 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let fodder = g.create_object(
            set.db.find_by_name("Cactuar").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        // Landfall: discard the Cactuar, draw a card.
        enter(&mut g, &set, "Forest", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, fodder);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(fodder), ZoneKind::Graveyard, "looted away");
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "and replaced");

        // Summon: a mana-value-3 Saga rises with finality and haste.
        let saga = g.create_object(
            set.db.find_by_name("Summon: Fenrir").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let summon = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == rydia && targets.as_slice() == [Target::Object(saga)]))
            .expect("Summon at X=3")
            .clone();
        apply_action(&mut g, &summon);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(saga));
        assert!(
            Keywords(g.objects.counter_keywords[saga.idx()]).has(Keywords::EXILES_WHEN_DYING),
            "finality counter"
        );
        assert!(
            mtg_core::rules::derived_keywords(&g, saga).has(Keywords::HASTE),
            "haste until end of turn"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn clash_of_the_eikons_takes_all_three() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P1);
        let saga1 = put(&mut g, &set, "Summon: Fenrir", PlayerId::P0);
        let saga2 = put(&mut g, &set, "Summon: Fenrir", PlayerId::P0);
        g.set_x_value(saga1, 2); // two lore
        g.set_x_value(saga2, 1); // one lore
        put(&mut g, &set, "Forest", PlayerId::P0);
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let spell = g.create_object(
            set.db.find_by_name("Clash of the Eikons").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        // Mode index 6 = all three lines: fight, rewind saga1, push saga2.
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 6, targets, .. }
                if *card == spell
                    && targets.as_slice()
                        == [
                            Target::Object(toad),
                            Target::Object(cactuar),
                            Target::Object(saga1),
                            Target::Object(saga2),
                        ]))
            .expect("the all-three cast, four targets")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(cactuar), ZoneKind::Graveyard, "lost the fight to a 4/4");
        assert_eq!(g.objects.damage[toad.idx()], 3, "took the 3/3's swing");
        assert_eq!(g.objects.x_value[saga1.idx()], 1, "one lore removed, no chapter");
        assert_eq!(g.objects.x_value[saga2.idx()], 2, "one lore added");
        g.assert_hash_consistent();
    }

    #[test]
    fn fang_feeds_on_graveyard_traffic_once_a_turn() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        put(&mut g, &set, "Fang, Fearless l'Cie", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..6 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let dead1 = g.create_object(
            set.db.find_by_name("Cactuar").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let dead2 = g.create_object(
            set.db.find_by_name("Gigantoad").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        // First exit this turn: draw a card, lose 1 life.
        mtg_core::rules::leave_graveyard(
            &mut g,
            dead1,
            ZoneKey::new(ZoneKind::Exile, PlayerId::P0),
        );
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "parked land + Fang's card");
        assert_eq!(g.players[PlayerId::P0.idx()].life, 19);
        // Second exit the same turn: nothing — once each turn.
        mtg_core::rules::leave_graveyard(
            &mut g,
            dead2,
            ZoneKey::new(ZoneKind::Exile, PlayerId::P0),
        );
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "the well is dry until next turn");
        assert_eq!(g.players[PlayerId::P0.idx()].life, 19);
        g.assert_hash_consistent();
    }

    #[test]
    fn blitzball_crowns_a_world_champion() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let sq = put(&mut g, &set, "Sidequest: Play Blitzball", PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // The pregame pump.
        mtg_core::rules::queue_trigger(&mut g, sq, TriggerKind::BeginCombat, None);
        resolve_stack(&mut g);
        assert_eq!(mtg_core::rules::derived_pt(&g, cactuar).0, 5, "+2/+0 warmup");

        // A championship game: someone took 6.
        g.set_combat_damage_taken_this_turn(PlayerId::P1, 6);
        mtg_core::rules::queue_trigger(&mut g, sq, TriggerKind::EndCombat, None);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, cactuar);
        resolve_stack(&mut g);
        assert_eq!(g.card(sq).name, "World Champion, Celestial Weapon", "transformed");
        assert_eq!(g.objects.attached_to[sq.idx()], cactuar, "and equipped");
        assert!(
            mtg_core::rules::derived_keywords(&g, cactuar).has(Keywords::DOUBLE_STRIKE),
            "Double Overdrive"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn chocobo_sidequest_raises_a_flock() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..5 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let sq = enter(&mut g, &set, "Sidequest: Raise a Chocobo", PlayerId::P0);
        resolve_stack(&mut g); // hatches the first Bird
        let birds = |g: &Game| {
            g.creatures_of(PlayerId::P0).filter(|&o| has_subtype(g, o, "Bird")).count()
        };
        assert_eq!(birds(&g), 1, "hatched");
        for _ in 0..3 {
            put(&mut g, &set, "Bird", PlayerId::P0);
        }
        // First main with a flock of four: the quest completes.
        mtg_core::rules::queue_trigger(&mut g, sq, TriggerKind::FirstMain, None);
        resolve_stack_until_choice(&mut g);
        let fetch = legal_actions(&g, &ConstraintSet::new())
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
            .expect("the transformed chocobo hunts a land")
            .clone();
        apply_action(&mut g, &fetch);
        resolve_stack(&mut g);
        assert_eq!(g.card(sq).name, "Black Chocobo", "transformed");
        assert!(g.is_creature(sq), "now a 2/2 Bird");
        g.assert_hash_consistent();
    }

    #[test]
    fn catch_a_fish_lands_dinner_and_a_campsite() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::Upkeep);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let sq = put(&mut g, &set, "Sidequest: Catch a Fish", PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        for _ in 0..3 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        for _ in 0..3 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let fish = lib_card(&mut g, &set, "Elixir", PlayerId::P0); // artifact on top
        mtg_core::rules::queue_trigger(&mut g, sq, TriggerKind::Upkeep, None);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let take = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("reveal and keep")
            .clone();
        apply_action(&mut g, &take);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(fish), ZoneKind::Hand, "dinner");
        assert_eq!(g.card(sq).name, "Cooking Campsite", "transformed");
        let food = g
            .permanents_of(PlayerId::P0)
            .find(|&o| g.card(o).name == "Food")
            .expect("a Food token");

        // The campsite feast: {3}, {T}, sacrifice the Food.
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let feast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, sacrifice, .. }
                if *source == sq && sacrifice.as_slice() == [food]))
            .expect("the feast")
            .clone();
        apply_action(&mut g, &feast);
        // Resolve the ability directly: the test driver would otherwise
        // roll into the end step, where the Cactuar bounces itself to hand
        // and the zone change strips the counter we want to observe.
        mtg_core::rules::resolve_top(&mut g);
        assert_eq!(g.objects.plus_counters[cactuar.idx()], 1, "everyone eats");
        g.assert_hash_consistent();
    }

    #[test]
    fn hunt_the_mark_summons_yiazmat() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let prey = put(&mut g, &set, "Cactuar", PlayerId::P1);
        for _ in 0..2 {
            put(&mut g, &set, "Treasure", PlayerId::P0);
        }
        put(&mut g, &set, "Swamp", PlayerId::P0);
        put(&mut g, &set, "Swamp", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let sq = enter(&mut g, &set, "Sidequest: Hunt the Mark", PlayerId::P0);
        settle(&mut g);
        let c = ConstraintSet::new();
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(prey)]))
            .expect("the entry bounty")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(prey), ZoneKind::Graveyard, "first kill");
        assert_eq!(g.players[PlayerId::P1.idx()].creatures_lost_this_turn, 1);

        // End step: a good hunting day pays a third Treasure — the Mark
        // appears.
        mtg_core::rules::queue_trigger(&mut g, sq, TriggerKind::EndStep, None);
        resolve_stack(&mut g);
        assert_eq!(g.card(sq).name, "Yiazmat, Ultimate Mark", "transformed");
        assert!(g.is_creature(sq));

        // His shrug: {1}{B}, sacrifice a Treasure.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let shrug = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, sacrifice, .. }
                if *source == sq && !sacrifice.is_empty()))
            .expect("feeds on the hoard")
            .clone();
        apply_action(&mut g, &shrug);
        resolve_stack(&mut g);
        assert!(
            mtg_core::rules::derived_keywords(&g, sq).has(Keywords::INDESTRUCTIBLE),
            "shrugged"
        );
        assert!(g.has_flag(sq, mtg_core::state::ObjFlags::TAPPED), "at the price of a rest");
        g.assert_hash_consistent();
    }

    #[test]
    fn vincent_grows_transforms_and_comes_back() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let vincent = put(&mut g, &set, "Vincent Valentine", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // An enemy 4/4 dies: four counters.
        mtg_core::rules::destroy_permanent(&mut g, toad);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[vincent.idx()], 4);

        // He attacks and unleashes the beast.
        mtg_core::rules::queue_trigger(&mut g, vincent, TriggerKind::Attacks, None);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let unleash = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("the beast within")
            .clone();
        apply_action(&mut g, &unleash);
        resolve_stack(&mut g);
        assert_eq!(g.card(vincent).name, "Galian Beast");

        // The beast dies: the man returns, tapped, front face up, fresh.
        mtg_core::rules::destroy_permanent(&mut g, vincent);
        assert_eq!(g.card(vincent).name, "Vincent Valentine", "reverted on exit");
        resolve_stack(&mut g);
        assert!(g.on_battlefield(vincent), "back on his feet");
        assert!(g.has_flag(vincent, mtg_core::state::ObjFlags::TAPPED));
        assert_eq!(g.objects.plus_counters[vincent.idx()], 0, "a fresh object");
        g.assert_hash_consistent();
    }

    #[test]
    fn zenos_completes_when_his_friend_departs() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let bystander = put(&mut g, &set, "Cactuar", PlayerId::P0);
        let friend = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let zenos = enter(&mut g, &set, "Zenos yae Galvus", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, friend);
        resolve_stack(&mut g);
        assert_eq!(
            mtg_core::rules::derived_pt(&g, bystander),
            (1, 1),
            "everyone else feels the pall"
        );
        assert_eq!(mtg_core::rules::derived_pt(&g, friend), (4, 4), "the friend is spared");

        // The friend departs: Zenos transcends.
        mtg_core::rules::destroy_permanent(&mut g, friend);
        mtg_core::rules::state_based_actions(&mut g);
        assert_eq!(g.card(zenos).name, "Shinryu, Transcendent Rival");
        assert_eq!(mtg_core::rules::derived_pt(&g, zenos), (8, 8));
        resolve_stack(&mut g);
        g.assert_hash_consistent();
    }

    #[test]
    fn serah_discounts_legends_and_crystallizes() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let serah = put(&mut g, &set, "Serah Farron", PlayerId::P0);
        put(&mut g, &set, "Swamp", PlayerId::P0);
        // {2}{B} Fang for a single Swamp: the first-legend discount.
        let fang = g.create_object(
            set.db.find_by_name("Fang, Fearless l'Cie").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == fang))
            .expect("{2} off the first legend of the turn")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(fang));

        // Two other legends on the field: she may crystallize at combat.
        let tidus = put(&mut g, &set, "Tidus, Blitzball Star", PlayerId::P0);
        mtg_core::rules::queue_trigger(&mut g, serah, TriggerKind::BeginCombat, None);
        resolve_stack_until_choice(&mut g);
        let seal = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("the crystal calls")
            .clone();
        apply_action(&mut g, &seal);
        resolve_stack(&mut g);
        assert_eq!(g.card(serah).name, "Crystallized Serah");
        assert!(!g.is_creature(serah), "an artifact now");
        let (p0, _) = mtg_core::rules::derived_pt(&g, tidus);
        let printed = set.db.get(set.db.find_by_name("Tidus, Blitzball Star").unwrap()).power;
        assert_eq!(p0, printed + 2, "the crystal rallies the legends");
        g.assert_hash_consistent();
    }

    #[test]
    fn jecht_becomes_the_final_aeon() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let jecht = put(&mut g, &set, "Jecht, Reluctant Guardian", PlayerId::P0);
        put(&mut g, &set, "Cactuar", PlayerId::P1);
        put(&mut g, &set, "Cactuar", PlayerId::P1);
        put(&mut g, &set, "Gigantoad", PlayerId::P1);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P1,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P1),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..6 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        mtg_core::rules::queue_trigger(
            &mut g,
            jecht,
            TriggerKind::CombatDamageToPlayer,
            Some(jecht.0),
        );
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let embrace = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("the Final Summoning")
            .clone();
        apply_action(&mut g, &embrace);
        resolve_stack_until_choice(&mut g);
        assert_eq!(g.card(jecht).name, "Braska's Final Aeon");
        assert_eq!(g.objects.x_value[jecht.idx()], 1, "Saga: first lore counter");
        // Chapter I suspended on the opponent's discard pick.
        let discard = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
            .expect("Jecht Beam: their discard, their choice")
            .clone();
        apply_action(&mut g, &discard);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P1).len(), 0, "discarded");
        assert_eq!(g.hand(PlayerId::P0).len(), 1, "and you draw");

        // Chapter III: two bodies of their choice.
        mtg_core::rules::queue_trigger(&mut g, jecht, TriggerKind::Chapter, Some(3));
        resolve_stack_until_choice(&mut g);
        let first = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
            .expect("Ultimate Jecht Shot, first body")
            .clone();
        apply_action(&mut g, &first);
        let second = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
            .expect("and the second")
            .clone();
        apply_action(&mut g, &second);
        resolve_stack(&mut g);
        assert_eq!(g.creatures_of(PlayerId::P1).count(), 1, "two of three, gone");
        g.assert_hash_consistent();
    }

    #[test]
    fn dion_primes_and_bahamut_spreads_wings() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        for _ in 0..6 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let dion = enter(&mut g, &set, "Dion, Bahamut's Dominant", PlayerId::P0);
        resolve_stack(&mut g); // the Knight token
        let knight = g
            .creatures_of(PlayerId::P0)
            .find(|&o| g.card(o).name == "Knight")
            .expect("a Knight token");
        assert!(
            mtg_core::rules::derived_keywords(&g, knight).has(Keywords::FLYING),
            "Dragonfire Dive lifts the cavalry on your turn"
        );

        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        g.clear_flag(dion, mtg_core::state::ObjFlags::SUMMONING_SICK); // a later turn
        let c = ConstraintSet::new();
        let ritual = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == dion))
            .expect("the priming ritual")
            .clone();
        apply_action(&mut g, &ritual);
        resolve_stack(&mut g);
        assert_eq!(g.card(dion).name, "Bahamut, Warden of Light");
        assert_eq!(g.objects.x_value[dion.idx()], 1, "first lore");
        // Chapter I resolved: Wings of Light on the others.
        assert!(g.objects.plus_counters[cactuar.idx()] >= 1, "wings for the Cactuar");
        g.assert_hash_consistent();
    }

    #[test]
    fn jill_bounces_and_shiva_mesmerizes() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        for _ in 0..5 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let jill = enter(&mut g, &set, "Jill, Shiva's Dominant", PlayerId::P0);
        settle(&mut g);
        let c = ConstraintSet::new();
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("the entry bounce")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(toad), ZoneKind::Hand, "sent home");

        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        g.clear_flag(jill, mtg_core::state::ObjFlags::SUMMONING_SICK); // a later turn
        let ritual = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == jill))
            .expect("the ritual")
            .clone();
        apply_action(&mut g, &ritual);
        resolve_stack(&mut g);
        assert_eq!(g.card(jill).name, "Shiva, Warden of Ice");
        // Chapter I auto-targeted the only creature (Shiva herself is
        // legal for Mesmerize): she can't be blocked this turn.
        assert!(
            mtg_core::rules::derived_keywords(&g, jill).has(Keywords::UNBLOCKABLE),
            "Mesmerize"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn clive_wakes_ifrit_and_it_lunges() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P1);
        for _ in 0..6 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let clive = put(&mut g, &set, "Clive, Ifrit's Dominant", PlayerId::P0);
        let c = ConstraintSet::new();
        let ritual = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == clive))
            .expect("the ritual")
            .clone();
        apply_action(&mut g, &ritual);
        settle(&mut g);
        assert_eq!(g.card(clive).name, "Ifrit, Warden of Inferno");
        // Chapter I: Lunge at the toad ("up to one" — targeted explicitly).
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("Lunge")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(toad), ZoneKind::Graveyard, "lunged flat by a 9/9");
        assert_eq!(g.objects.damage[clive.idx()], 4, "took the toad's 4 back");
        g.assert_hash_consistent();
    }

    #[test]
    fn joshua_loots_and_phoenix_rebirths() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for _ in 0..5 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        put(&mut g, &set, "Plains", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..6 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let joshua = put(&mut g, &set, "Joshua, Phoenix's Dominant", PlayerId::P0);
        let dead = g.create_object(
            set.db.find_by_name("Cactuar").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let ritual = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == joshua))
            .expect("the ritual")
            .clone();
        apply_action(&mut g, &ritual);
        resolve_stack(&mut g);
        assert_eq!(g.card(joshua).name, "Phoenix, Warden of Fire");
        assert_eq!(g.players[PlayerId::P1.idx()].life, 18, "Rising Flames, chapter I");

        // Chapter III: rebirth the Cactuar, then home to Joshua.
        mtg_core::rules::queue_trigger(&mut g, joshua, TriggerKind::Chapter, Some(3));
        resolve_stack_until_choice(&mut g);
        choose(&mut g, dead);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(dead), "reborn");
        assert_eq!(g.card(joshua).name, "Joshua, Phoenix's Dominant", "home again");
        g.assert_hash_consistent();
    }

    #[test]
    fn kuja_gathers_wizards_and_trances() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::EndStep);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let kuja = put(&mut g, &set, "Kuja, Genome Sorcerer", PlayerId::P0);
        put(&mut g, &set, "Wizard", PlayerId::P0);
        put(&mut g, &set, "Wizard", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // His nightly token is the fourth Wizard (he is one himself).
        mtg_core::rules::queue_trigger(&mut g, kuja, TriggerKind::EndStep, None);
        resolve_stack(&mut g);
        assert_eq!(g.card(kuja).name, "Trance Kuja, Fate Defied");

        // Flare Star: a Wizard's damage is doubled in the funnel.
        let (_, vp, amt) =
            mtg_core::rules::replace_damage(&g, kuja, None, Some(PlayerId::P1), 3);
        assert_eq!((vp, amt), (Some(PlayerId::P1), 6), "double that damage instead");
        g.assert_hash_consistent();
    }

    #[test]
    fn kefka_courts_ruin() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let kefka = put(&mut g, &set, "Kefka, Court Mage", PlayerId::P0);
        put(&mut g, &set, "Cactuar", PlayerId::P1);
        for _ in 0..8 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        let my_card = g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let their_card = g.create_object(
            set.db.find_by_name("Elixir").unwrap(),
            PlayerId::P1,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P1),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..8 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // The court trick: land + artifact discarded = two types, two cards.
        mtg_core::rules::queue_trigger(&mut g, kefka, TriggerKind::EntersBattlefield, None);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, my_card);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, their_card);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), 2, "two card types, two draws");

        // The {8} coup: their sacrifice, his godhood.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let c = ConstraintSet::new();
        let coup = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == kefka))
            .expect("the coup")
            .clone();
        apply_action(&mut g, &coup);
        resolve_stack_until_choice(&mut g);
        let their_pick = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
            .expect("their sacrifice, their choice")
            .clone();
        apply_action(&mut g, &their_pick);
        resolve_stack(&mut g);
        assert_eq!(g.card(kefka).name, "Kefka, Ruler of Ruin");
        assert_eq!(g.creatures_of(PlayerId::P1).count(), 0, "the court is ruined");

        // Ruin's dividend: their life loss on your turn is your card flow.
        let before = g.hand(PlayerId::P0).len();
        mtg_core::rules::lose_life(&mut g, PlayerId::P1, 2);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), before + 2, "draw that many");
        g.assert_hash_consistent();
    }

    #[test]
    fn sephiroth_ascends_on_the_fourth_toll() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let seph = put(&mut g, &set, "Sephiroth, Fabled SOLDIER", PlayerId::P0);
        let fodder: Vec<ObjId> =
            (0..5).map(|_| put(&mut g, &set, "Cactuar", PlayerId::P0)).collect();
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        // Four deaths, four drains, and the fourth completes him.
        for &f in &fodder[..4] {
            mtg_core::rules::destroy_permanent(&mut g, f);
            resolve_stack(&mut g);
        }
        assert_eq!(g.players[PlayerId::P1.idx()].life, 16, "four drains");
        assert_eq!(g.players[PlayerId::P0.idx()].life, 24);
        assert_eq!(g.card(seph).name, "Sephiroth, One-Winged Angel");

        // Super Nova: the emblem keeps the bell tolling after ascension.
        mtg_core::rules::destroy_permanent(&mut g, fodder[4]);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, 15, "the emblem drains on");
        g.assert_hash_consistent();
    }

    #[test]
    fn garland_returns_as_chaos_and_chaos_never_stays_dead() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let garland = g.create_object(
            set.db.find_by_name("Garland, Knight of Cornelia").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
            false,
        );
        for _ in 0..4 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        for _ in 0..3 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let c = ConstraintSet::new();
        let rise = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == garland))
            .expect("the grave opens")
            .clone();
        apply_action(&mut g, &rise);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(garland));
        assert_eq!(g.card(garland).name, "Chaos, the Endless");

        // Chaos dies: the bottom of the library, never the grave.
        mtg_core::rules::destroy_permanent(&mut g, garland);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(garland), ZoneKind::Library);
        assert_eq!(g.objects.pos[garland.idx()], 0, "the bottom");
        assert_eq!(g.card(garland).name, "Garland, Knight of Cornelia", "front face");
        g.assert_hash_consistent();
    }

    #[test]
    fn terra_fishes_and_esper_terra_echoes() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for _ in 0..6 {
            put(&mut g, &set, "Mountain", PlayerId::P0);
        }
        let echo_src = put(&mut g, &set, "A Realm Reborn", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for _ in 0..4 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        let bait = lib_card(&mut g, &set, "Ride the Shoopuf", PlayerId::P0); // enchantment on top
        for _ in 0..4 {
            lib_card(&mut g, &set, "Forest", PlayerId::P1);
        }
        let terra = enter(&mut g, &set, "Terra, Magical Adept", PlayerId::P0);
        resolve_stack_until_choice(&mut g);
        choose(&mut g, bait);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(bait), ZoneKind::Hand, "fished from the mill");

        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        g.clear_flag(terra, mtg_core::state::ObjFlags::SUMMONING_SICK);
        let c = ConstraintSet::new();
        let trance = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, .. } if *source == terra))
            .expect("Trance")
            .clone();
        apply_action(&mut g, &trance);
        // Chapter I auto-targets the only nonlegendary enchantment.
        resolve_stack(&mut g);
        assert_eq!(g.card(terra).name, "Esper Terra");
        let _ = echo_src;
        let copies = g
            .permanents_of(PlayerId::P0)
            .filter(|&o| g.card(o).name == "A Realm Reborn")
            .count();
        assert_eq!(copies, 2, "the echo stands beside the original");
        g.assert_hash_consistent();
    }

    #[test]
    fn limit_break_makes_a_beast_that_naps() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        for _ in 0..5 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let spell = g.create_object(
            set.db.find_by_name("Vincent's Limit Break").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        // Hellmasker: mode 2, {1}{B} plus {3}.
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode: 2, targets, .. }
                if *card == spell && targets.as_slice() == [Target::Object(cactuar)]))
            .expect("Hellmasker tier")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        assert_eq!(mtg_core::rules::derived_pt(&g, cactuar), (7, 2), "the chosen body");

        // It dies this turn: only a nap.
        mtg_core::rules::destroy_permanent(&mut g, cactuar);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(cactuar), "back up");
        assert!(g.has_flag(cactuar, mtg_core::state::ObjFlags::TAPPED), "tapped");
        g.assert_hash_consistent();
    }

    #[test]
    fn leviathan_sends_the_tide_out_and_sings() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let levi = put(&mut g, &set, "Summon: Leviathan", PlayerId::P0);
        let lubber = put(&mut g, &set, "Cactuar", PlayerId::P1);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        mtg_core::rules::queue_trigger(&mut g, levi, TriggerKind::Chapter, Some(1));
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(lubber), ZoneKind::Hand, "the tide went out");
        assert!(g.on_battlefield(levi), "the Leviathan stays");

        // Chapter II arms the song; its own attack draws.
        mtg_core::rules::queue_trigger(&mut g, levi, TriggerKind::Chapter, Some(2));
        resolve_stack(&mut g);
        let before = g.hand(PlayerId::P0).len();
        mtg_core::rules::queue_trigger(&mut g, levi, TriggerKind::Attacks, None);
        resolve_stack(&mut g);
        assert_eq!(g.hand(PlayerId::P0).len(), before + 1, "the song pays");
        g.assert_hash_consistent();
    }

    #[test]
    fn emperor_spends_on_spellcraft_and_descends() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let emperor = put(&mut g, &set, "The Emperor of Palamecia", PlayerId::P0);
        put(&mut g, &set, "Cactuar", PlayerId::P1); // a target for Thunder
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let bolt = g.create_object(
            set.db.find_by_name("Thunder Magic").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let bomb = g.create_object(
            set.db.find_by_name("Blazing Bomb").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let acts = legal_actions(&g, &c);
        assert!(
            acts.iter().any(|a| matches!(a, Action::CastSpell { card, payment, .. }
                if *card == bolt && payment.sources().any(|s| s == emperor))),
            "his mana casts noncreature spells"
        );
        assert!(
            !acts.iter().any(|a| matches!(a, Action::CastSpell { card, .. } if *card == bomb)),
            "never creatures"
        );

        // Three big spells: the demon.
        for _ in 0..3 {
            mtg_core::rules::queue_trigger(
                &mut g,
                emperor,
                TriggerKind::CastNoncreature,
                Some(4),
            );
            resolve_stack(&mut g);
        }
        assert_eq!(g.card(emperor).name, "The Lord Master of Hell");

        // Starfall reads the graveyard's spell count.
        for _ in 0..2 {
            g.create_object(
                set.db.find_by_name("Fire Magic").unwrap(),
                PlayerId::P0,
                ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
                false,
            );
        }
        mtg_core::rules::queue_trigger(&mut g, emperor, TriggerKind::Attacks, None);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P1.idx()].life, 18, "Starfall for two");
        g.assert_hash_consistent();
    }

    #[test]
    fn venat_draws_once_and_hydaelyn_blesses() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let venat = put(&mut g, &set, "Venat, Heart of Hydaelyn", PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        let relic = put(&mut g, &set, "Elixir", PlayerId::P1);
        for _ in 0..10 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..6 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let fang = g.create_object(
            set.db.find_by_name("Fang, Fearless l'Cie").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == fang))
            .expect("castable")
            .clone();
        let before = g.hand(PlayerId::P0).len();
        apply_action(&mut g, &cast);
        resolve_stack(&mut g);
        // Fang left the hand (-1), Venat's cantrip drew (+1).
        assert_eq!(g.hand(PlayerId::P0).len(), before, "a legendary cast pays a card");

        // Hero's Sundering: exile the relic, become the crystal.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let sunder = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, targets, .. }
                if *source == venat && targets.as_slice() == [Target::Object(relic)]))
            .expect("Hero's Sundering")
            .clone();
        apply_action(&mut g, &sunder);
        resolve_stack(&mut g);
        assert_eq!(g.zone_of(relic), ZoneKind::Exile);
        assert_eq!(g.card(venat).name, "Hydaelyn, the Mothercrystal");

        // Blessing of Light: the Cactuar shrugs off destruction until the
        // controller's next turn.
        mtg_core::rules::queue_trigger(&mut g, venat, TriggerKind::BeginCombat, None);
        settle(&mut g);
        let bless = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(cactuar)]))
            .expect("the blessing")
            .clone();
        apply_action(&mut g, &bless);
        resolve_stack(&mut g);
        assert_eq!(g.objects.plus_counters[cactuar.idx()], 1);
        mtg_core::rules::destroy_permanent(&mut g, cactuar);
        assert!(g.on_battlefield(cactuar), "blessed: indestructible");
        g.assert_hash_consistent();
    }

    #[test]
    fn ultimecia_compresses_time() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::EndStep);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ult = put(&mut g, &set, "Ultimecia, Time Sorceress", PlayerId::P0);
        for _ in 0..5 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        for _ in 0..5 {
            put(&mut g, &set, "Swamp", PlayerId::P0);
        }
        for _ in 0..8 {
            g.create_object(
                set.db.find_by_name("Forest").unwrap(),
                PlayerId::P0,
                ZoneKey::new(ZoneKind::Graveyard, PlayerId::P0),
                false,
            );
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        mtg_core::rules::queue_trigger(&mut g, ult, TriggerKind::EndStep, None);
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let pay = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("the ritual is on offer")
            .clone();
        apply_action(&mut g, &pay);
        // Eight cards out of the graveyard, one pick at a time.
        for _ in 0..8 {
            let pick = legal_actions(&g, &c)
                .iter()
                .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Object(_), .. }))
                .expect("an exile pick")
                .clone();
            apply_action(&mut g, &pick);
        }
        resolve_stack(&mut g);
        assert_eq!(g.card(ult).name, "Ultimecia, Omnipotent");
        assert_eq!(g.zone(ZoneKind::Graveyard, PlayerId::P0).len(), 0, "eight exiled");
        assert_eq!(g.extra_turns, 1, "Time Compression");
        g.assert_hash_consistent();
    }

    #[test]
    fn jidoor_adventure_round_trip() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for _ in 0..6 {
            put(&mut g, &set, "Island", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for _ in 0..4 {
            lib_card(&mut g, &set, "Forest", PlayerId::P0);
        }
        for _ in 0..6 {
            lib_card(&mut g, &set, "Forest", PlayerId::P1);
        }
        let jidoor = g.create_object(
            set.db.find_by_name("Jidoor, Aristocratic Capital").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        // The Adventure half casts while the land waits (CR 715.3a).
        let overture = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, mode, .. }
                if *card == jidoor && *mode == mtg_core::movegen::ADVENTURE_MODE))
            .expect("Overture on offer")
            .clone();
        apply_action(&mut g, &overture);
        assert_eq!(g.card(jidoor).name, "Overture", "the spell face on the stack");
        resolve_stack(&mut g);
        assert_eq!(
            g.zone(ZoneKind::Library, PlayerId::P1).len(),
            3,
            "half their library, rounded down"
        );
        assert_eq!(g.zone_of(jidoor), ZoneKind::Exile);
        assert_eq!(g.card(jidoor).name, "Jidoor, Aristocratic Capital", "reverted");

        // And the land plays from exile, entering tapped.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let play = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::PlayLand(o) if *o == jidoor))
            .expect("playable from exile, indefinitely")
            .clone();
        apply_action(&mut g, &play);
        assert!(g.on_battlefield(jidoor));
        assert!(g.has_flag(jidoor, mtg_core::state::ObjFlags::TAPPED), "enters tapped");
        g.assert_hash_consistent();
    }

    #[test]
    fn esper_origins_returns_as_maduin_from_the_grave() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        for _ in 0..6 {
            put(&mut g, &set, "Forest", PlayerId::P0);
        }
        lib_card(&mut g, &set, "Forest", PlayerId::P0); // one card: single-stage surveil
        for _ in 0..3 {
            lib_card(&mut g, &set, "Forest", PlayerId::P1);
        }
        let spell = g.create_object(
            set.db.find_by_name("Esper Origins").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        let c = ConstraintSet::new();
        // From the hand: surveil, life, graveyard.
        let cast = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("castable")
            .clone();
        apply_action(&mut g, &cast);
        resolve_stack_until_choice(&mut g);
        let keep = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("surveil pick")
            .clone();
        apply_action(&mut g, &keep);
        resolve_stack(&mut g);
        assert_eq!(g.players[PlayerId::P0.idx()].life, 22);
        assert_eq!(g.zone_of(spell), ZoneKind::Graveyard, "a hand cast rests");

        // From the graveyard: the Esper rises instead.
        g.set_priority(PlayerId::P0);
        g.set_passes(0);
        let flashback = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::CastSpell { card, .. } if *card == spell))
            .expect("flashback on offer")
            .clone();
        apply_action(&mut g, &flashback);
        resolve_stack_until_choice(&mut g);
        let keep = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(0), .. }))
            .expect("surveil pick, again")
            .clone();
        apply_action(&mut g, &keep);
        resolve_stack(&mut g);
        assert!(g.on_battlefield(spell), "the Esper rises");
        assert_eq!(g.card(spell).name, "Summon: Esper Maduin");
        assert!(
            Keywords(g.objects.counter_keywords[spell.idx()]).has(Keywords::EXILES_WHEN_DYING),
            "with a finality counter"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn crystal_fragments_awaken_alexander() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PostCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let shard = put(&mut g, &set, "Crystal Fragments", PlayerId::P0);
        let mine = put(&mut g, &set, "Cactuar", PlayerId::P0);
        put(&mut g, &set, "Gigantoad", PlayerId::P1);
        for _ in 0..7 {
            put(&mut g, &set, "Plains", PlayerId::P0);
        }
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        let c = ConstraintSet::new();
        let awaken = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ActivateAbility { source, index: 1, .. } if *source == shard))
            .expect("the awakening")
            .clone();
        apply_action(&mut g, &awaken);
        resolve_stack(&mut g);
        assert_eq!(g.card(shard).name, "Summon: Alexander");
        // Chapter I resolved: sanctuary this turn.
        assert!(g.players[PlayerId::P0.idx()].creature_damage_shield);
        let (vo, _, amt) =
            mtg_core::rules::replace_damage(&g, shard, Some(mine), None, 5);
        assert_eq!((vo, amt), (None, 0), "all damage to your creatures prevented");

        // Chapter III: judgment taps their board.
        mtg_core::rules::queue_trigger(&mut g, shard, TriggerKind::Chapter, Some(3));
        resolve_stack(&mut g);
        assert!(
            g.creatures_of(PlayerId::P1)
                .all(|o| g.has_flag(o, mtg_core::state::ObjFlags::TAPPED)),
            "tapped flat"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn ultima_blights_the_land() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let ultima = put(&mut g, &set, "Ultima, Origin of Oblivion", PlayerId::P0);
        let town = put(&mut g, &set, "Treno, Dark City", PlayerId::P1);
        let eden = put(&mut g, &set, "Eden, Seat of the Sanctum", PlayerId::P0);
        g.create_object(
            set.db.find_by_name("Forest").unwrap(),
            PlayerId::P0,
            ZoneKey::new(ZoneKind::Hand, PlayerId::P0),
            false,
        );
        for p in [PlayerId::P0, PlayerId::P1] {
            for _ in 0..4 {
                lib_card(&mut g, &set, "Forest", p);
            }
        }
        mtg_core::rules::queue_trigger(&mut g, ultima, TriggerKind::Attacks, None);
        settle(&mut g);
        let c = ConstraintSet::new();
        let aim = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(town)]))
            .expect("blight aims at their Town")
            .clone();
        apply_action(&mut g, &aim);
        resolve_stack(&mut g);
        assert!(
            Keywords(g.objects.counter_keywords[town.idx()]).has(Keywords::BLIGHT),
            "blighted"
        );
        assert!(
            !mtg_core::rules::has_subtype_derived(&g, town, "Town"),
            "loses all land types"
        );
        let opts = mtg_core::movegen::mana_options(&g, PlayerId::P1);
        let town_opts: Vec<_> = opts.iter().filter(|m| m.source == town).collect();
        assert_eq!(town_opts.len(), 1);
        assert!(town_opts[0].colorless, "only {{T}}: Add {{C}} remains");

        // And every colorless land tap of Ultima's controller echoes.
        let mut pool = mtg_core::mana::ManaPool::default();
        mtg_core::movegen::pay_taps(
            &mut g,
            &mtg_core::mana::Payment { taps: vec![(eden, None)] },
            &mut pool,
        );
        assert_eq!(pool.colorless, 2, "an additional {{C}}");
        g.assert_hash_consistent();
    }

    #[test]
    fn weapons_vendor_fits_a_blade_for_one() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::BeginCombat);
        g.set_active(PlayerId::P0);
        g.set_priority(PlayerId::P0);
        let vendor = put(&mut g, &set, "Weapons Vendor", PlayerId::P0);
        let blade = put(&mut g, &set, "Excalibur II", PlayerId::P0);
        let cactuar = put(&mut g, &set, "Cactuar", PlayerId::P0);
        let forest = put(&mut g, &set, "Forest", PlayerId::P0);
        mtg_core::rules::queue_trigger(
            &mut g,
            vendor,
            TriggerKind::BeginCombat,
            None,
        );
        resolve_stack_until_choice(&mut g);
        let c = ConstraintSet::new();
        let pay = legal_actions(&g, &c)
            .iter()
            .find(|a| matches!(a, Action::MakeChoice { pick: Pick::Index(1), .. }))
            .expect("a fitting fee is on offer")
            .clone();
        apply_action(&mut g, &pay);
        resolve_stack(&mut g);
        assert!(g.has_flag(forest, mtg_core::state::ObjFlags::TAPPED), "the {{1}} was paid");
        assert_eq!(
            g.objects.attached_to[blade.idx()],
            cactuar,
            "the blade finds its wielder"
        );
        g.assert_hash_consistent();
    }

    #[test]
    fn absolute_virtue_shields_its_keeper() {
        let set = fin();
        let mut g = game(&set);
        g.set_step(mtg_core::ids::Step::PreCombatMain);
        g.set_active(PlayerId::P1);
        g.set_priority(PlayerId::P1);
        put(&mut g, &set, "Absolute Virtue", PlayerId::P0);
        let toad = put(&mut g, &set, "Gigantoad", PlayerId::P0);
        let forest_id = set.db.find_by_name("Forest").unwrap();
        g.create_object(forest_id, PlayerId::P1, ZoneKey::new(ZoneKind::Hand, PlayerId::P1), false);

        // The opponent's burn can aim at your creature, never at you.
        let lion = enter(&mut g, &set, "Lion Heart", PlayerId::P1);
        settle(&mut g);
        let c = ConstraintSet::new();
        let actions = legal_actions(&g, &c);
        assert!(
            !actions.iter().any(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Player(PlayerId::P0)])),
            "protected: not a legal target for the opponent"
        );
        let bolt = actions
            .iter()
            .find(|a| matches!(a, Action::ChooseTriggerTargets { targets, .. }
                if targets.as_slice() == [Target::Object(toad)]))
            .expect("creatures are still fair game")
            .clone();
        apply_action(&mut g, &bolt);
        resolve_stack(&mut g);
        assert_eq!(g.objects.damage[toad.idx()], 2, "the toad is not protected");
        let _ = lion;


        // Unblocked combat damage to the protected player is prevented.
        let raider = put(&mut g, &set, "Dwarven Castle Guard", PlayerId::P1);
        g.set_step(mtg_core::ids::Step::DeclareAttackers);
        g.set_priority(PlayerId::P1);
        apply_action(&mut g, &Action::DeclareAttackers(vec![raider]));
        let mut fuel = 200;
        while g.step != mtg_core::ids::Step::PostCombatMain && fuel > 0 && !g.is_game_over() {
            let c2 = ConstraintSet::new();
            if !mtg_core::rules::advance_to_decision(&mut g, &c2) {
                break;
            }
            let actions = legal_actions(&g, &c2);
            let choice = actions
                .iter()
                .find(|a| matches!(a, Action::PassPriority))
                .cloned()
                .unwrap_or_else(|| actions[0].clone());
            apply_action(&mut g, &choice);
            fuel -= 1;
        }
        assert_eq!(g.players[PlayerId::P0.idx()].life, 20, "combat damage prevented");
        g.assert_hash_consistent();
    }
}

#[cfg(test)]
mod census {
    use super::*;

    #[test]
    #[ignore = "diagnostic listing, run on demand"]
    fn print_unverified() {
        let set = load_from_disk().unwrap();
        for i in 0..set.db.len() {
            let c = set.db.get(i as u16);
            if !c.verified {
                println!("UNVERIFIED\t{}", c.name);
            }
        }
    }
}
