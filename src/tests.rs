//! 《冰冷的她醒来之前》规则、隔离与模拟测试
//!
//! 职责：
//!   1. 核对人数牌库、监禁、调和门槛与优先顺胜利。
//!   2. 断言其他席位看不到手牌、调和区与质疑牌的实例编号。
//!   3. 用兜底策略打完三人局和四人局。

use alloc::{format, string::String, vec::Vec};
use plugin_sdk::{AtpPlugin, PluginRng, abi::*};
use serde_json::{Value, json};

use crate::{
    BeforeSheWakes,
    cards::{Card, Role, build_deck, hand_size, harmony_need},
    state::{Board, Difficulty, FaceUp, Stage},
};

/// 确定性 SplitMix64 伪随机源。
struct Seeded(u64);

impl PluginRng for Seeded {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

struct PanicRng;

impl PluginRng for PanicRng {
    fn next_u64(&mut self) -> u64 {
        panic!("放入调和区、质疑和新闻传牌不得消耗随机数");
    }
}

fn players(count: u32) -> Vec<RoomPlayer> {
    (1..=count)
        .map(|seat_no| RoomPlayer {
            id: format!("p{seat_no}"),
            seat_no,
            player_type: PlayerType::Ai,
            display_name: format!("{seat_no}号"),
        })
        .collect()
}

fn init(count: u32, seed: u64) -> InitGameOutput {
    BeforeSheWakes
        .init_game(
            InitGameInput {
                room_id: "wake-test".into(),
                config: json!({}),
                players: players(count),
                rng_seed: seed,
            },
            &mut Seeded(seed),
        )
        .expect("开局成功")
}

fn action(kind: &str, payload: Value) -> GameAction {
    GameAction {
        action_type: kind.into(),
        payload,
        client_req_id: None,
        expected_phase_seq: None,
    }
}

fn viewer(id: &str, access: ViewerAccess) -> ViewerContext {
    ViewerContext {
        viewer_id: id.into(),
        role_id: (access == ViewerAccess::Player).then(|| "player".into()),
        team_id: None,
        access,
    }
}

fn view_of(state: &PluginState, id: &str, access: ViewerAccess) -> ProjectedView {
    BeforeSheWakes
        .project_view(ProjectViewInput {
            state: state.clone(),
            viewer: viewer(id, access),
        })
        .expect("投影成功")
}

fn apply(
    state: &PluginState,
    actor: &str,
    kind: &str,
    payload: Value,
    rng: &mut impl PluginRng,
) -> ApplyActionOutput {
    BeforeSheWakes
        .apply_action(
            ApplyActionInput {
                state: state.clone(),
                actor_id: actor.into(),
                action: action(kind, payload),
            },
            rng,
        )
        .expect("动作成功")
}

fn card(id: &str, role: Role) -> Card {
    Card {
        id: id.into(),
        role,
    }
}

fn board(count: usize) -> Board {
    let seats = (1..=count)
        .map(|seat| PlayerSeatView {
            actor_id: format!("p{seat}"),
            seat_no: seat as u32,
            display_name: format!("{seat}号"),
        })
        .collect();
    let mut board = Board::open("room".into(), seats);
    board.stage = Stage::Play;
    board.difficulty = Some(Difficulty::Standard);
    board.active = "p1".into();
    board
}

#[test]
fn deck_sizes_match_the_original_bags() {
    assert_eq!(build_deck(3).len(), 18);
    assert_eq!(build_deck(4).len(), 24);
    assert_eq!(build_deck(5).len(), 25);
    assert_eq!(build_deck(6).len(), 24);
    assert!(
        build_deck(3)
            .iter()
            .all(|card| card.role != Role::Accomplice)
    );
    assert_eq!(
        build_deck(5)
            .iter()
            .filter(|card| card.role == Role::Library)
            .count(),
        3
    );
    for count in 3..=6 {
        assert_eq!(build_deck(count).len(), hand_size(count) * count);
        assert_eq!(harmony_need(count), [0, 0, 0, 9, 8, 7, 6][count]);
    }
}

#[test]
fn same_seed_deals_the_same_council_starter() {
    let mut first = Seeded(7);
    let mut second = Seeded(7);
    let mut board = board(4);
    let mut again = board.clone();
    board
        .begin(Difficulty::Standard, &mut first, &mut Vec::new())
        .unwrap();
    again
        .begin(Difficulty::Standard, &mut second, &mut Vec::new())
        .unwrap();
    assert_eq!(board.hands, again.hands);
    assert_eq!(board.council_id, again.council_id);
    assert_eq!(board.active, board.council_id.clone().unwrap());
    assert!(
        board
            .hand(board.active.as_str())
            .iter()
            .any(|card| card.role == Role::Council)
    );
}

#[test]
fn culprit_cannot_be_played_and_standard_locks_the_last_card() {
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("s01", Role::Culprit),
        card("s02", Role::Alien),
        card("s03", Role::Lady),
    ]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .push(card("s04", Role::Home));
    let state = PluginState {
        data: game.encode().unwrap(),
        phase: game.phase(),
        identities: Default::default(),
    };
    let invalid = BeforeSheWakes
        .validate_action(ValidateActionInput {
            state: state.data.clone(),
            actor_id: "p1".into(),
            action: action("harmony", json!({"card_id": "s01"})),
        })
        .unwrap();
    assert!(matches!(invalid, ValidationResult::Invalid { .. }));

    game.hands.get_mut("p1").unwrap().clear();
    game.hands
        .get_mut("p1")
        .unwrap()
        .extend([card("s01", Role::ClassRep), card("s02", Role::Alien)]);
    let rejected = BeforeSheWakes
        .validate_action(ValidateActionInput {
            state: game.encode().unwrap(),
            actor_id: "p1".into(),
            action: action(
                "face",
                json!({"card_id": "s01", "target_id": "p2", "give_id": "s02"}),
            ),
        })
        .unwrap();
    assert!(matches!(rejected, ValidationResult::Invalid { .. }));

    game.difficulty = Some(Difficulty::Chaos);
    let allowed = BeforeSheWakes
        .validate_action(ValidateActionInput {
            state: game.encode().unwrap(),
            actor_id: "p1".into(),
            action: action(
                "face",
                json!({"card_id": "s01", "target_id": "p2", "give_id": "s02"}),
            ),
        })
        .unwrap();
    assert_eq!(allowed, ValidationResult::Valid);
}

#[test]
fn play_projects_confirmed_drops_only_for_the_acting_player() {
    let mut game = board(3);
    game.hands
        .get_mut("p1")
        .unwrap()
        .extend([card("s01", Role::Lady), card("s02", Role::Culprit)]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .push(card("s03", Role::Health));
    let state = encode(&game);
    let view = view_of(&state, "p1", ViewerAccess::Player);
    let (_, zones, _) = table_scene(&view);
    let hand = zones
        .iter()
        .find(|zone| zone.slot == TableSlot::Hand)
        .unwrap();
    let actions = table_scene(&view).2;
    assert_eq!(actions.len(), 3);
    for action in actions {
        let offer = view.allowed_actions.iter().find(|a| a.action_type == action.action_type).unwrap();
        assert!(action.bindings.contains(&TableBinding::cards("hand", "card_id")));
        let choices = offer.payload_schema["properties"]["card_id"]["enum"].as_array().unwrap();
        assert!(choices.contains(&json!(hand.cards[0].instance_id)));
        assert!(!choices.contains(&json!(hand.cards[1].instance_id)));
    }
    assert!(actions.iter().any(|a| a.action_type == "doubt" && a.bindings.contains(&TableBinding::seats("target_id"))));

    for view in [
        view_of(&state, "p2", ViewerAccess::Player),
        view_of(&state, "spectator", ViewerAccess::Spectator),
    ] {
        assert!(table_scene(&view).2.is_empty());
    }
}

#[test]
fn unplayed_effects_do_not_change_other_views_or_agent_contexts() {
    let mut game = board(4);
    let roles = [
        Role::Discipline, Role::Lady, Role::ClassRep,
        Role::Home, Role::Health, Role::Accomplice,
    ];
    for (i, role) in roles.iter().enumerate() {
        game.hands.get_mut("p1").unwrap().push(card(&format!("secret-{i}"), *role));
    }
    game.hands.get_mut("p2").unwrap().push(card("their-card", Role::News));
    game.harmony.push(card("hidden", Role::Council));
    for id in ["played-1", "played-2"] {
        game.face_up.push(FaceUp { actor_id: "p2".into(), card: card(id, Role::Library) });
    }
    let state = encode(&game);
    for (i, role) in roles.iter().enumerate() {
        let step = apply(&state, "p1", "face", json!({"card_id": format!("secret-{i}")}), &mut PanicRng);
        assert!(step.events.is_empty());
        let after = Board::decode(step.state.data.clone()).unwrap();
        let mine = after.project(viewer("p1", ViewerAccess::Player));
        assert!(mine.allowed_actions.iter().any(|a| a.action_type == "aim"));
        assert!(mine.private_state["action_hint"].as_str().unwrap().contains(role.name()));
        assert_eq!(mine.public_state, game.project(viewer("p1", ViewerAccess::Player)).public_state);
        for (id, access) in [
            ("p2", ViewerAccess::Player),
            ("guest", ViewerAccess::Spectator),
            ("p1", ViewerAccess::Spectator),
            ("gm", ViewerAccess::GameMaster),
            ("watch", ViewerAccess::AuthorizedSpectator),
            ("replay", ViewerAccess::AuthorizedReplay),
        ] {
            // 模型从裁剪投影获取上下文，待选目标不能改变其他席位的任何可见字段。
            assert_eq!(json!(game.project(viewer(id, access))), json!(after.project(viewer(id, access))));
        }
    }
}

#[test]
fn face_without_a_target_asks_for_a_seat_before_resolving() {
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("s01", Role::Lady),
        card("s02", Role::Alien),
        card("s03", Role::Home),
    ]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .extend([card("s04", Role::News), card("s05", Role::Health)]);
    game.hands
        .get_mut("p3")
        .unwrap()
        .extend([card("s06", Role::Council), card("s07", Role::Infected)]);
    let state = PluginState {
        data: game.encode().unwrap(),
        phase: game.phase(),
        identities: Default::default(),
    };
    let checked = BeforeSheWakes
        .validate_action(ValidateActionInput {
            state: state.data.clone(),
            actor_id: "p1".into(),
            action: action("face", json!({"card_id": "s01"})),
        })
        .unwrap();
    assert_eq!(checked, ValidationResult::Valid);
    let waiting = apply(
        &state,
        "p1",
        "face",
        json!({"card_id": "s01"}),
        &mut Seeded(1),
    );
    let view = view_of(&waiting.state, "p1", ViewerAccess::Player);
    let aim = view
        .allowed_actions
        .iter()
        .find(|item| item.action_type == "aim")
        .expect("缺目标时应提供 aim 动作");
    assert_schema_1_3_layout(&view);
    assert_eq!(
        aim.payload_schema["properties"]["target_id"]["oneOf"],
        json!([
            {"const": "p2", "title": "2号"},
            {"const": "p3", "title": "3号"}
        ])
    );
    assert!(
        view.private_state["hand"]
            .as_array()
            .unwrap()
            .iter()
            .any(|card| card["card_id"] == "s01")
    );
    let fallback = BeforeSheWakes
        .get_fallback_action(FallbackActionInput {
            state: waiting.state.clone(),
            actor_id: "p1".into(),
        })
        .unwrap()
        .expect("缺目标时仍有兜底");
    assert_eq!(fallback.action_type, "aim");
    let resolved = apply(
        &waiting.state,
        "p1",
        "aim",
        fallback.payload,
        &mut Seeded(2),
    );
    let after = view_of(&resolved.state, "p1", ViewerAccess::Player);
    assert!(
        after
            .allowed_actions
            .iter()
            .any(|item| item.action_type == "answer")
    );
    assert!(
        !after.private_state["hand"]
            .as_array()
            .unwrap()
            .iter()
            .any(|card| card["card_id"] == "s01")
    );
}

#[test]
fn news_passes_the_cards_chosen_before_any_card_arrives() {
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("a", Role::News),
        card("a2", Role::Alien),
        card("a3", Role::Health),
    ]);
    game.hands.get_mut("p2").unwrap().extend([
        card("b", Role::Library),
        card("b2", Role::Lady),
        card("b3", Role::Home),
    ]);
    game.hands.get_mut("p3").unwrap().extend([
        card("c", Role::Discipline),
        card("c2", Role::Genius),
        card("c3", Role::Council),
    ]);
    let mut events = Vec::new();
    game.apply(
        "p1",
        crate::actions::Action::Face {
            card_id: "a".into(),
            target_id: None,
            give_id: None,
            slot: None,
        },
        &mut PanicRng,
        &mut events,
    )
    .unwrap();
    assert!(matches!(
        game.pending,
        Some(crate::state::Pending::News { .. })
    ));
    let waiting = game.project(viewer("p2", ViewerAccess::Player));
    assert!(waiting.allowed_actions.is_empty());
    assert!(waiting.private_state["action_hint"].is_null());
    assert!(game.fallback("p2").is_none());
    assert!(game.parse_action("p2", &action("pass_card", json!({"card_id": "b"}))).is_err());
    game.apply(
        "p1",
        crate::actions::Action::PassCard("a2".into()),
        &mut PanicRng,
        &mut events,
    )
    .unwrap();
    assert!(
        !game.hand("p2").iter().any(|card| card.id == "a2"),
        "传牌要等所有人选定后再同时交给左手边"
    );
    let waiting = game.project(viewer("p2", ViewerAccess::Player));
    assert!(waiting.allowed_actions.iter().any(|a| a.action_type == "pass_card"));
    assert!(waiting.public_state["summary"].as_str().unwrap().contains("还需 2 人"));
    for (id, access) in [("p2", ViewerAccess::Player), ("p3", ViewerAccess::Player),
                         ("guest", ViewerAccess::Spectator)] {
        assert!(!json!(game.project(viewer(id, access))).to_string().contains("\"a2\""));
    }
    game.apply(
        "p2",
        crate::actions::Action::PassCard("b".into()),
        &mut PanicRng,
        &mut events,
    )
    .unwrap();
    game.apply(
        "p3",
        crate::actions::Action::PassCard("c".into()),
        &mut PanicRng,
        &mut events,
    )
    .unwrap();
    assert!(game.hand("p2").iter().any(|card| card.id == "a2"));
    for id in ["p1", "p2", "p3"] {
        let data = json!(game.project(viewer(id, ViewerAccess::Player))).to_string();
        assert_eq!(data.contains("\"a2\""), id == "p2");
    }
    assert!(game.hand("p3").iter().any(|card| card.id == "b"));
    assert!(game.hand("p1").iter().any(|card| card.id == "c"));
    assert!(game.pending.is_none());
}

#[test]
fn accomplice_moves_only_a_card_in_front_of_herself() {
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("a", Role::Accomplice),
        card("a2", Role::Alien),
        card("a3", Role::Health),
    ]);
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("mine", Role::Lady));
    game.doubts
        .get_mut("p2")
        .unwrap()
        .push(card("theirs", Role::Library));
    game.apply(
        "p1",
        crate::actions::Action::Face {
            card_id: "a".into(),
            target_id: Some("p2".into()),
            give_id: None,
            slot: Some(0),
        },
        &mut PanicRng,
        &mut Vec::new(),
    )
    .unwrap();
    assert!(game.doubts["p1"].is_empty());
    assert!(game.doubts["p2"].iter().any(|card| card.id == "mine"));
    assert!(game.doubts["p2"].iter().any(|card| card.id == "theirs"));
}

#[test]
fn imprisonment_compares_all_seats_and_ignores_non_positive_or_full_tie() {
    let mut game = board(3);
    assert!(game.imprisoned().is_empty());

    // 只有一人收到 0 分或负分质疑牌时，全员仍按 0 分同分处理，无人监禁。
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d0", Role::Home));
    assert!(game.imprisoned().is_empty());
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d-1", Role::Alien));
    assert!(game.imprisoned().is_empty());

    // 仅有一名玩家面前有正分质疑牌（其余席位无牌按 0 计）时，该玩家被监禁。
    game.doubts.get_mut("p1").unwrap().clear();
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d1", Role::Council));
    assert_eq!(game.imprisoned(), vec!["p1".to_string()]);

    // 含宇宙人 -1 抵消后若仍大于 0，照常监禁；抵消到 0 则无人监禁。
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d-alien", Role::Alien));
    assert_eq!(game.imprisoned(), vec!["p1".to_string()]);
    game.doubts.get_mut("p1").unwrap().clear();
    game.doubts
        .get_mut("p1")
        .unwrap()
        .extend([card("d-h", Role::Health), card("d-a", Role::Alien)]);
    assert!(game.imprisoned().is_empty());

    // 两人并列最高且第三人无质疑牌（0 分）时，并列两人均被监禁。
    game.doubts.get_mut("p1").unwrap().clear();
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d1", Role::Council));
    game.doubts
        .get_mut("p2")
        .unwrap()
        .extend([card("d2", Role::Health), card("d3", Role::ClassRep)]);
    assert_eq!(game.imprisoned(), vec!["p1".to_string(), "p2".to_string()]);

    // 全员同分时无人监禁。
    game.doubts
        .get_mut("p3")
        .unwrap()
        .extend([card("d4", Role::Genius), card("d5", Role::Lady)]);
    assert!(game.imprisoned().is_empty());
}

#[test]
fn single_suspected_culprit_is_imprisoned_and_home_wins_when_harmony_fails() {
    let mut game = board(3);
    game.hands
        .get_mut("p1")
        .unwrap()
        .push(card("s18", Role::Home));
    game.hands
        .get_mut("p2")
        .unwrap()
        .push(card("s03", Role::Culprit));
    game.hands
        .get_mut("p3")
        .unwrap()
        .push(card("s01", Role::Alien));
    game.harmony
        .extend([card("s16", Role::News), card("s10", Role::Library)]);
    game.doubts
        .get_mut("p2")
        .unwrap()
        .extend([card("s07", Role::Genius), card("s05", Role::ClassRep)]);

    game.judge(&mut Vec::new());
    let outcome = game.outcome.as_ref().expect("已结算");
    assert_eq!(outcome.imprisoned, vec!["p2".to_string()]);
    assert!(!outcome.harmony_ok);
    assert_eq!(outcome.winner_ids, vec!["p1".to_string()]);
}

#[test]
fn victory_follows_priority_and_the_harmony_threshold() {
    let mut game = board(3);
    game.hands
        .get_mut("p1")
        .unwrap()
        .push(card("i1", Role::Alien));
    game.hands
        .get_mut("p2")
        .unwrap()
        .push(card("i2", Role::Infected));
    game.hands
        .get_mut("p3")
        .unwrap()
        .push(card("i3", Role::Culprit));
    game.harmony.push(card("h", Role::Home));
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d1", Role::Council));
    game.doubts
        .get_mut("p2")
        .unwrap()
        .push(card("d2", Role::Health));
    game.judge(&mut Vec::new());
    assert_eq!(game.victory().unwrap().winner_ids, vec!["p1".to_string()]);

    let mut failed = board(3);
    failed
        .hands
        .get_mut("p1")
        .unwrap()
        .push(card("i1", Role::Alien));
    failed
        .hands
        .get_mut("p2")
        .unwrap()
        .push(card("i2", Role::Infected));
    failed
        .hands
        .get_mut("p3")
        .unwrap()
        .push(card("i3", Role::Home));
    failed.harmony.push(card("h", Role::Health));
    failed.judge(&mut Vec::new());
    assert_eq!(failed.outcome.unwrap().winner_ids, vec!["p2".to_string()]);

    let mut culprit = board(4);
    culprit
        .hands
        .get_mut("p1")
        .unwrap()
        .push(card("i1", Role::Culprit));
    culprit
        .hands
        .get_mut("p2")
        .unwrap()
        .push(card("i2", Role::Accomplice));
    culprit
        .hands
        .get_mut("p3")
        .unwrap()
        .push(card("i3", Role::Council));
    culprit
        .hands
        .get_mut("p4")
        .unwrap()
        .push(card("i4", Role::Lady));
    culprit.harmony.extend([
        card("h1", Role::Council),
        card("h2", Role::Council),
        card("h3", Role::Council),
    ]);
    culprit
        .doubts
        .get_mut("p3")
        .unwrap()
        .push(card("d", Role::Health));
    culprit
        .doubts
        .get_mut("p4")
        .unwrap()
        .push(card("d2", Role::Home));
    culprit.judge(&mut Vec::new());
    let winners = culprit.victory().unwrap().winner_ids;
    assert_eq!(winners, vec!["p1".to_string(), "p2".to_string()]);
}

#[test]
fn health_reclaims_another_played_card_but_not_health() {
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("own", Role::Health),
        card("keep", Role::Alien),
        card("spare", Role::Home),
    ]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .extend([card("p2a", Role::News), card("p2b", Role::Lady)]);
    game.hands
        .get_mut("p3")
        .unwrap()
        .extend([card("p3a", Role::Council), card("p3b", Role::Library)]);
    game.face_up.push(FaceUp {
        actor_id: "p2".into(),
        card: card("played-health", Role::Health),
    });
    game.face_up.push(FaceUp {
        actor_id: "p3".into(),
        card: card("played-council", Role::Council),
    });
    let state = encode(&game);
    let resolved = apply(
        &state,
        "p1",
        "face",
        json!({"card_id": "own"}),
        &mut Seeded(4),
    );
    let after = Board::decode(resolved.state.data).unwrap();
    assert!(
        after
            .face_up
            .iter()
            .any(|played| played.card.id == "played-health")
    );
    assert!(
        !after
            .face_up
            .iter()
            .any(|played| played.card.id == "played-council")
    );
    assert!(
        after
            .hand("p1")
            .iter()
            .any(|card| card.id == "played-council")
    );

    let mut several = board(3);
    several.hands.get_mut("p1").unwrap().extend([
        card("own", Role::Health),
        card("keep", Role::Alien),
        card("spare", Role::Home),
    ]);
    several
        .hands
        .get_mut("p2")
        .unwrap()
        .extend([card("p2a", Role::News), card("p2b", Role::Lady)]);
    several.face_up.push(FaceUp {
        actor_id: "p2".into(),
        card: card("played-lady", Role::Lady),
    });
    several.face_up.push(FaceUp {
        actor_id: "p2".into(),
        card: card("played-news", Role::News),
    });
    let waiting = apply(
        &encode(&several),
        "p1",
        "face",
        json!({"card_id": "own"}),
        &mut Seeded(5),
    );
    let mid = Board::decode(waiting.state.data.clone()).unwrap();
    assert!(matches!(
        mid.pending,
        Some(crate::state::Pending::Aim { .. })
    ));
    assert!(mid.hand("p1").iter().any(|card| card.id == "own"));
    let chosen = apply(
        &waiting.state,
        "p1",
        "aim",
        json!({"slot": 1}),
        &mut Seeded(6),
    );
    let done = Board::decode(chosen.state.data).unwrap();
    assert!(done.hand("p1").iter().any(|card| card.id == "played-news"));
    assert!(
        done.face_up
            .iter()
            .any(|played| played.card.id == "played-lady")
    );
}

#[test]
fn library_and_peek_results_stay_in_the_authorized_drawer() {
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("lib", Role::Library),
        card("keep", Role::Alien),
        card("spare", Role::Home),
        card("peek", Role::Discipline),
    ]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .extend([card("p2a", Role::News), card("p2b", Role::Lady)]);
    game.hands
        .get_mut("p3")
        .unwrap()
        .extend([card("p3a", Role::Council), card("p3b", Role::Health)]);
    game.harmony.extend([
        card("h-council", Role::Council),
        card("h-culprit", Role::Culprit),
    ]);
    game.doubts
        .get_mut("p3")
        .unwrap()
        .push(card("hidden-doubt", Role::Infected));
    let seen = apply(
        &encode(&game),
        "p1",
        "face",
        json!({"card_id": "lib"}),
        &mut Seeded(7),
    );
    let mut game = Board::decode(seen.state.data).unwrap();
    game.active = "p1".into();
    let waiting = apply(
        &encode(&game),
        "p1",
        "face",
        json!({"card_id": "peek"}),
        &mut Seeded(8),
    );
    let peeked = apply(
        &waiting.state,
        "p1",
        "aim",
        json!({"target_id": "p2"}),
        &mut Seeded(9),
    );
    let mine = view_of(&peeked.state, "p1", ViewerAccess::Player);
    let table = scene_text(&mine);
    assert!(table.contains("宇宙人"));
    assert!(
        !table.contains("犯人") && !table.contains("新闻部") && !table.contains("大小姐"),
        "{table}"
    );
    let (_, mine_zones, _) = table_scene(&mine);
    assert!(mine_zones.iter().any(|zone| {
        zone.id == "hand"
            && zone.cards.iter().all(|card| {
                card.detail.as_ref().is_some_and(|detail| !detail.is_empty())
                    && card.detail_placement.is_none()
            })
    }));
    assert!(mine.ui_directives.iter().any(|directive| matches!(directive, UiDirective::SecretDrawer { entries, press_to_reveal: true }
        if entries.iter().filter_map(|entry| entry.asset_id.as_deref()).collect::<Vec<_>>() == ["news", "lady", "council", "culprit"])));

    for access in [ViewerAccess::Player, ViewerAccess::Spectator] {
        let other = view_of(&peeked.state, "p3", access);
        assert!(!other.ui_directives.iter().any(|directive| matches!(directive, UiDirective::SecretDrawer { entries, .. }
            if entries.iter().any(|entry| entry.asset_id.as_deref() == Some("culprit") || entry.label.starts_with("窥视记录")))));
        assert!(!scene_text(&other).contains("犯人"));
    }
    for access in [
        ViewerAccess::GameMaster,
        ViewerAccess::AuthorizedSpectator,
        ViewerAccess::AuthorizedReplay,
    ] {
        // 即使特权视角的标识与当前行动席位相同，也只能查看底牌。
        let god = view_of(&peeked.state, "p2", access);
        assert!(god.allowed_actions.is_empty());
        assert!(!scene_text(&god).contains("犯人"));
        assert!(god.ui_directives.iter().any(|directive| matches!(directive, UiDirective::SecretDrawer { entries, press_to_reveal: false }
            if entries.iter().any(|entry| entry.label == "调和区 · 第 2 张" && entry.asset_id.as_deref() == Some("culprit"))
                && entries.iter().any(|entry| entry.label.ends_with("质疑牌") && entry.asset_id.as_deref() == Some("infected"))
                && entries.iter().any(|entry| entry.label.ends_with("手牌") && entry.asset_id.as_deref() == Some("news")))));
    }

    let mut over = Board::decode(peeked.state.data).unwrap();
    over.hands
        .get_mut("p1")
        .unwrap()
        .retain(|card| card.role == Role::Alien);
    over.hands
        .get_mut("p2")
        .unwrap()
        .retain(|card| card.role == Role::Lady);
    over.hands
        .get_mut("p3")
        .unwrap()
        .retain(|card| card.role == Role::Health);
    over.judge(&mut Vec::new());
    let view = view_of(&encode(&over), "p2", ViewerAccess::Player);
    assert_eq!(view.public_state["summary"], over.note);
    let public = scene_text(&view);
    assert!(
        public.contains("身份 大小姐") && public.contains("身份 保健委员"),
        "{public}"
    );
    assert!(
        public.contains("调和区公开") && public.contains("学生会长") && public.contains("犯人"),
        "{public}"
    );
    assert!(over.note.contains("1号是宇宙人") && over.note.contains("2号是大小姐"));
}

fn encode(game: &Board) -> PluginState {
    PluginState {
        data: game.encode().unwrap(),
        phase: game.phase(),
        identities: Default::default(),
    }
}

fn find_table_scene(node: &LayoutNode) -> Option<(&[TableSeat], &[TableZone], &[TableAction])> {
    match node {
        LayoutNode::Item {
            content: StageComponent::TableScene { seats, zones, actions },
            ..
        } => Some((seats, zones, actions)),
        LayoutNode::Row { children, .. } | LayoutNode::Column { children, .. } => {
            children.iter().find_map(find_table_scene)
        }
        LayoutNode::Item { .. } => None,
    }
}

fn table_scene(view: &ProjectedView) -> (&[TableSeat], &[TableZone], &[TableAction]) {
    view.ui_directives
        .iter()
        .find_map(|directive| match directive {
            UiDirective::Layout { root } => find_table_scene(root),
            _ => None,
        })
        .expect("视图应包含布局树中的牌桌")
}

fn assert_non_empty_layout(node: &LayoutNode) {
    match node {
        LayoutNode::Row { children, .. } | LayoutNode::Column { children, .. } => {
            assert!(!children.is_empty(), "布局容器不得为空");
            for child in children {
                assert_non_empty_layout(child);
            }
        }
        LayoutNode::Item { .. } => {}
    }
}

fn assert_schema_1_3_layout(view: &ProjectedView) {
    let layouts: Vec<_> = view
        .ui_directives
        .iter()
        .filter_map(|directive| match directive {
            UiDirective::Layout { root } => Some(root),
            _ => None,
        })
        .collect();
    assert_eq!(layouts.len(), 1, "每份投影应只包含一棵布局树");
    assert_non_empty_layout(layouts[0]);
    let raw = serde_json::to_string(&view.ui_directives).expect("序列化指令");
    assert!(!raw.contains("target_selector"), "不得再下发 target_selector");
    assert!(!raw.contains("center_note"), "不得再下发 center_note");
}

fn scene_text(view: &ProjectedView) -> String {
    assert_schema_1_3_layout(view);
    let mut text = String::from(view.public_state["summary"].as_str().unwrap());
    let (seats, zones, _) = table_scene(view);
    for seat in seats {
        text.push(' ');
        text.push_str(&seat.status);
        for card in &seat.shown {
            text.push(' ');
            text.push_str(&card.alt);
        }
    }
    for zone in zones {
        text.push(' ');
        text.push_str(&zone.label);
        for card in &zone.cards {
            text.push(' ');
            text.push_str(&card.alt);
        }
    }
    text
}

#[test]
fn hidden_card_ids_stay_with_their_owner() {
    let dealt = init(3, 11);
    let mine = view_of(&dealt.state, "p1", ViewerAccess::Player);
    let hand = mine.private_state["hand"].as_array().unwrap();
    assert!(!hand.is_empty());
    let ids: Vec<String> = hand
        .iter()
        .map(|card| card["card_id"].as_str().unwrap().to_owned())
        .collect();
    let other = view_of(&dealt.state, "p2", ViewerAccess::Player);
    let spectator = view_of(&dealt.state, "guest", ViewerAccess::Spectator);
    assert!(
        BeforeSheWakes
            .query_agent_context(QueryAgentContextInput {
                state: dealt.state.clone(),
                viewer: viewer("p2", ViewerAccess::Player),
                query: AgentQuery::Describe,
            })
            .unwrap()
            .is_none()
    );
    let public_events = serde_json::to_string(
        &dealt
            .events
            .iter()
            .filter(|event| event.visibility == VisibilityScope::Public)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let leaked = serde_json::to_string(&other).unwrap()
        + &serde_json::to_string(&spectator).unwrap()
        + &public_events;
    for id in ids {
        assert!(!leaked.contains(&id), "{id} 出现在其他席位");
    }
    assert!(spectator.private_state.as_object().unwrap().is_empty());
    assert!(spectator.allowed_actions.is_empty());
}

#[test]
fn fallback_finishes_three_and_four_player_games() {
    for (count, seed) in [(3, 3_u64), (4, 9)] {
        let mut state = init(count, seed).state;
        let mut rng = Seeded(seed);
        for _ in 0..240 {
            if BeforeSheWakes
                .check_victory(CheckVictoryInput {
                    state: state.data.clone(),
                })
                .unwrap()
                .is_some()
            {
                break;
            }
            let actor = state.phase.active_speaker_id.clone().expect("对局尚未结束");
            let fallback = BeforeSheWakes
                .get_fallback_action(FallbackActionInput {
                    state: state.clone(),
                    actor_id: actor.clone(),
                })
                .unwrap()
                .expect("持麦席位有兜底");
            let checked = BeforeSheWakes
                .validate_action(ValidateActionInput {
                    state: state.data.clone(),
                    actor_id: actor.clone(),
                    action: fallback.clone(),
                })
                .unwrap();
            assert_eq!(checked, ValidationResult::Valid);
            state = BeforeSheWakes
                .apply_action(
                    ApplyActionInput {
                        state,
                        actor_id: actor,
                        action: fallback,
                    },
                    &mut rng,
                )
                .unwrap()
                .state;
        }
        let victory = BeforeSheWakes
            .check_victory(CheckVictoryInput { state: state.data })
            .unwrap();
        assert!(victory.is_some(), "{count} 人兜底对局应结束");
    }
}

fn filter_step_events(events: &[NewEvent], viewer: &ViewerContext) -> Vec<GameEvent> {
    events
        .iter()
        .enumerate()
        .filter(|(_, event)| match &event.visibility {
            VisibilityScope::Public => true,
            VisibilityScope::Players { targets } => {
                viewer.access == ViewerAccess::Player && targets.contains(&viewer.viewer_id)
            }
            _ => false,
        })
        .map(|(index, event)| GameEvent {
            seq: index as u64 + 1,
            event_type: event.event_type.clone(),
            actor_id: event.actor_id.clone(),
            payload: event.payload.clone(),
            visibility: event.visibility.clone(),
            created_at_ms: 0,
        })
        .collect()
}

#[test]
fn presentation_tracks_hand_instances_and_isolates_peeks() {
    // 1. 开局发牌：仅持有者得到带 instance_id 的明面抽牌，旁观者与他席不泄露编号。
    let dealt = init(3, 19);
    let p1_view = view_of(&dealt.state, "p1", ViewerAccess::Player);
    let (_, p1_zones, _) = table_scene(&p1_view);
    let hand_ids: Vec<_> = p1_zones
        .iter()
        .find(|z| z.id == "hand")
        .map(|z| {
            z.cards
                .iter()
                .filter_map(|c| c.instance_id.as_deref())
                .collect::<Vec<_>>()
        })
        .expect("手牌区应存在");
    assert_eq!(hand_ids.len(), 6);

    let v_p1 = viewer("p1", ViewerAccess::Player);
    let v_p2 = viewer("p2", ViewerAccess::Player);
    let v_spec = viewer("guest", ViewerAccess::Spectator);

    let pres_p1 = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: dealt.state.clone(),
            viewer: v_p1.clone(),
            step_events: filter_step_events(&dealt.events, &v_p1),
        })
        .unwrap()
        .expect("开局应生成演出脚本");
    assert!(pres_p1.cues.iter().any(|c| c.kind == MotionKind::Shuffle));
    assert!(pres_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Draw
            && c.face == Some(CardFace::Up)
            && matches!(&c.to, Some(BoardAnchor::Instance { id }) if hand_ids.contains(&id.as_str()))
    }));
    assert!(pres_p1.cues.iter().any(|c| c.kind == MotionKind::Focus));

    let pres_spec = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: dealt.state.clone(),
            viewer: v_spec.clone(),
            step_events: filter_step_events(&dealt.events, &v_spec),
        })
        .unwrap()
        .expect("观战方也应看到公开开局演出");
    let spec_json = serde_json::to_string(&pres_spec).unwrap();
    for id in &hand_ids {
        assert!(!spec_json.contains(id), "观战方演出脚本泄露手牌编号 {id}");
    }
    assert!(pres_spec.cues.iter().all(|c| c.face != Some(CardFace::Up)));

    // 2. 风纪委员与图书委员查验：本人明面窥视并递入暗屉，旁观与他席仅见牌背。
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("lib", Role::Library),
        card("disc", Role::Discipline),
        card("keep", Role::Alien),
    ]);
    game.hands.get_mut("p2").unwrap().extend([
        card("p2-culprit", Role::Culprit),
        card("p2-lady", Role::Lady),
    ]);
    game.hands
        .get_mut("p3")
        .unwrap()
        .extend([card("p3-health", Role::Health), card("p3-news", Role::News)]);
    game.harmony.push(card("h-council", Role::Council));

    let lib_out = apply(
        &encode(&game),
        "p1",
        "face",
        json!({"card_id": "lib"}),
        &mut Seeded(3),
    );
    let lib_p1 = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: lib_out.state.clone(),
            viewer: v_p1.clone(),
            step_events: filter_step_events(&lib_out.events, &v_p1),
        })
        .unwrap()
        .unwrap();
    assert!(
        lib_p1
            .cues
            .iter()
            .any(|c| c.kind == MotionKind::Peek && c.face == Some(CardFace::Up))
    );
    assert!(lib_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Deliver && c.to == Some(BoardAnchor::slot("secret_drawer"))
    }));

    let lib_p2 = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: lib_out.state.clone(),
            viewer: v_p2.clone(),
            step_events: filter_step_events(&lib_out.events, &v_p2),
        })
        .unwrap()
        .unwrap();
    let lib_p2_json = serde_json::to_string(&lib_p2).unwrap();
    assert!(!lib_p2_json.contains("council") && !lib_p2_json.contains("h-council"));
    assert!(
        lib_p2
            .cues
            .iter()
            .any(|c| c.kind == MotionKind::Peek && c.face == Some(CardFace::Down))
    );

    let mut next_board = Board::decode(lib_out.state.data).unwrap();
    next_board.active = "p1".into();
    let disc_out = apply(
        &encode(&next_board),
        "p1",
        "face",
        json!({"card_id": "disc", "target_id": "p2"}),
        &mut Seeded(4),
    );
    let disc_p1 = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: disc_out.state.clone(),
            viewer: v_p1.clone(),
            step_events: filter_step_events(&disc_out.events, &v_p1),
        })
        .unwrap()
        .unwrap();
    assert!(disc_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Peek
            && c.face == Some(CardFace::Up)
            && matches!(&c.subject, Some(MotionSubject::Asset { asset_id, .. }) if asset_id == "culprit")
    }));
    assert!(disc_p1.cues.iter().any(|c| {
        c.kind == MotionKind::Peek
            && c.face == Some(CardFace::Up)
            && matches!(&c.subject, Some(MotionSubject::Asset { asset_id, .. }) if asset_id == "lady")
    }));

    for (label, v) in [("p2", &v_p2), ("guest", &v_spec)] {
        let pres = BeforeSheWakes
            .project_presentation(ProjectPresentationInput {
                state: disc_out.state.clone(),
                viewer: v.clone(),
                step_events: filter_step_events(&disc_out.events, v),
            })
            .unwrap()
            .unwrap();
        let text = serde_json::to_string(&pres).unwrap();
        assert!(
            !text.contains("culprit") && !text.contains("p2-culprit"),
            "{label} 不得从风纪查验演出脚本获知目标手牌：{text}"
        );
        assert!(
            pres.cues
                .iter()
                .any(|c| c.kind == MotionKind::Peek && c.face == Some(CardFace::Down))
        );
    }
}

#[test]
fn presentation_covers_home_swap_doubt_and_game_resolved() {
    let mut game = board(3);
    game.hands
        .get_mut("p1")
        .unwrap()
        .extend([card("home", Role::Home), card("keep1", Role::Alien)]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .push(card("keep2", Role::Infected));
    game.hands
        .get_mut("p3")
        .unwrap()
        .push(card("keep3", Role::Culprit));
    game.harmony.push(card("h1", Role::Council));
    game.doubts
        .get_mut("p1")
        .unwrap()
        .push(card("d1", Role::Council));
    game.doubts
        .get_mut("p2")
        .unwrap()
        .push(card("d2", Role::Health));

    let v_p1 = viewer("p1", ViewerAccess::Player);
    let out = apply(
        &encode(&game),
        "p1",
        "face",
        json!({"card_id": "home", "give_id": "keep1", "slot": 0}),
        &mut Seeded(5),
    );
    let pres = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: out.state.clone(),
            viewer: v_p1.clone(),
            step_events: filter_step_events(&out.events, &v_p1),
        })
        .unwrap()
        .expect("归宅部与终局结算应生成演出脚本");
    assert!(pres.cues.iter().any(|c| c.kind == MotionKind::Swap));
    assert!(pres.cues.iter().any(|c| c.kind == MotionKind::Count));
    assert!(pres.cues.iter().any(|c| c.kind == MotionKind::Flip));
    assert!(pres.cues.iter().any(|c| c.kind == MotionKind::Eliminate));
    assert!(pres.cues.iter().any(|c| c.kind == MotionKind::Phase));
}

#[test]
fn genius_tongue_is_only_visible_to_the_genius_player() {
    let mut game = board(4);
    game.hands
        .get_mut("p1")
        .unwrap()
        .extend([card("g1", Role::Genius), card("k1", Role::Council)]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .extend([card("c2", Role::Culprit), card("k2", Role::Lady)]);
    game.hands
        .get_mut("p3")
        .unwrap()
        .extend([card("a3", Role::Alien), card("k3", Role::Health)]);
    game.hands
        .get_mut("p4")
        .unwrap()
        .extend([card("k4", Role::News), card("k4b", Role::Home)]);

    let genius_out = apply(
        &encode(&game),
        "p1",
        "face",
        json!({"card_id": "g1"}),
        &mut PanicRng,
    );
    assert!(genius_out.events.iter().all(|event| {
        event.event_type != "tongue" && event.event_type != "card_face_up"
    }));
    let waiting = view_of(&genius_out.state, "p1", ViewerAccess::Player);
    assert!(waiting.public_state.get("face_up").is_none());
    assert_eq!(waiting.public_state["hand_counts"], game.project(viewer("p1", ViewerAccess::Player)).public_state["hand_counts"]);
    assert!(waiting.active_speaker_id.is_none());
    assert!(waiting.private_state.get("tongues").is_none());
    let alien_turn = view_of(&genius_out.state, "p3", ViewerAccess::Player);
    let hidden = Board::decode(genius_out.state.data.clone()).unwrap();
    for (id, access) in [
        ("p2", ViewerAccess::Player),
        ("p4", ViewerAccess::Player),
        ("guest", ViewerAccess::Spectator),
        ("p3", ViewerAccess::Spectator),
    ] {
        assert_eq!(json!(game.project(viewer(id, access))), json!(hidden.project(viewer(id, access))));
    }
    assert_eq!(alien_turn.active_speaker_id.as_deref(), Some("p3"));
    assert!(alien_turn.allowed_actions.iter().any(|item| item.action_type == "pretend"));
    let pretend_out = apply(
        &genius_out.state,
        "p3",
        "pretend",
        json!({"yes": true}),
        &mut PanicRng,
    );

    // 只有打出秀才的 p1 能看到 p2（犯人）与 p3（假扮的宇宙人）的「舌头」。
    let v_p1 = viewer("p1", ViewerAccess::Player);
    let p1_view = view_of(&pretend_out.state, "p1", ViewerAccess::Player);
    assert!(p1_view.public_state.get("tongues").is_none());
    assert_eq!(p1_view.private_state["tongues"], json!(["p2", "p3"]));
    let (p1_seats, _, _) = table_scene(&p1_view);
    let p1_tongue_seats: Vec<_> = p1_seats
        .iter()
        .filter(|s| s.badges.iter().any(|b| b.label == "舌头"))
        .map(|s| s.actor_id.as_str())
        .collect();
    assert_eq!(p1_tongue_seats, vec!["p2", "p3"]);
    assert!(p1_view.ui_directives.iter().any(|d| matches!(
        d,
        UiDirective::SecretDrawer { entries, press_to_reveal: true }
            if entries.iter().any(|e| e.label == "秀才观察 · 2号" && e.asset_id.as_deref() == Some("culprit"))
                && entries.iter().any(|e| e.label == "秀才观察 · 3号" && e.asset_id.as_deref() == Some("culprit"))
    )));

    // 假扮选定前不翻牌、不亮舌头；选定后秀才才同时看到两张犯人牌。
    assert!(
        BeforeSheWakes
            .project_presentation(ProjectPresentationInput {
                state: genius_out.state.clone(),
                viewer: v_p1.clone(),
                step_events: filter_step_events(&genius_out.events, &v_p1),
            })
            .unwrap()
            .is_none()
    );
    let p1_pres_pretend = BeforeSheWakes
        .project_presentation(ProjectPresentationInput {
            state: pretend_out.state.clone(),
            viewer: v_p1.clone(),
            step_events: filter_step_events(&pretend_out.events, &v_p1),
        })
        .unwrap()
        .unwrap();
    assert!(
        p1_pres_pretend
            .cues
            .iter()
            .any(|c| c.kind == MotionKind::Badge && c.result.as_deref() == Some("舌头"))
    );
    let flip_group = p1_pres_pretend
        .cues
        .iter()
        .find(|c| {
            c.kind == MotionKind::Move
                && matches!(&c.subject, Some(MotionSubject::Asset { asset_id, .. }) if asset_id == "genius")
        })
        .expect("秀才牌应翻开")
        .group;
    let peeks: Vec<_> = p1_pres_pretend
        .cues
        .iter()
        .filter(|c| c.kind == MotionKind::Peek)
        .collect();
    assert_eq!(peeks.len(), 2);
    assert!(peeks.iter().all(|c| {
        c.group == flip_group
            && matches!(&c.subject, Some(MotionSubject::Asset { asset_id, .. }) if asset_id == "culprit")
    }));

    // 其他玩家与普通观战者均不得看到任何舌头标记、暗屉记录或演出提示。
    for (id, access) in [
        ("p2", ViewerAccess::Player),
        ("p3", ViewerAccess::Player),
        ("p4", ViewerAccess::Player),
        ("guest", ViewerAccess::Spectator),
    ] {
        let other_view = view_of(&pretend_out.state, id, access);
        assert!(other_view.public_state.get("tongues").is_none());
        let serialized_view = serde_json::to_string(&other_view).unwrap();
        assert!(
            !serialized_view.contains("秀才观察"),
            "{id} 不应看到秀才观察记录：{serialized_view}"
        );
        let (other_seats, _, _) = table_scene(&other_view);
        assert!(
            other_seats
                .iter()
                .all(|s| s.badges.iter().all(|b| b.label != "舌头"))
        );

        let v_other = viewer(id, access);
        for (st, evs) in [
            (&genius_out.state, &genius_out.events),
            (&pretend_out.state, &pretend_out.events),
        ] {
            let filtered = filter_step_events(evs, &v_other);
            assert!(filtered.iter().all(|e| e.event_type != "tongue"));
            if let Some(pres) = BeforeSheWakes
                .project_presentation(ProjectPresentationInput {
                    state: st.clone(),
                    viewer: v_other.clone(),
                    step_events: filtered,
                })
                .unwrap()
            {
                let text = serde_json::to_string(&pres).unwrap();
                assert!(!text.contains("舌头"), "{id} 演出脚本不得泄露舌头：{text}");
            }
        }
    }

    // 授权复盘/GM 仅在底牌抽屉中查看秀才观察记录。
    let god = view_of(&pretend_out.state, "gm", ViewerAccess::AuthorizedReplay);
    assert!(god.ui_directives.iter().any(|d| matches!(
        d,
        UiDirective::SecretDrawer { entries, press_to_reveal: false }
            if entries.iter().any(|e| e.label == "秀才观察 · 1号" && e.content.contains("2号"))
                && entries.iter().any(|e| e.label == "秀才观察 · 1号" && e.content.contains("3号"))
    )));
}

fn harmony_prompt(game: &Board, actor: &str) -> String {
    let view = view_of(&encode(game), actor, ViewerAccess::Player);
    let mut env = minijinja::Environment::new();
    env.set_undefined_behavior(minijinja::UndefinedBehavior::Strict);
    env.render_str(include_str!("../prompts/harmony.j2"), &view)
        .expect("调和提示只能依赖当前席位的投影")
}

#[test]
fn harmony_prompt_distinguishes_card_count_from_points_and_respects_peeks() {
    let mut game = board(5);
    assert!(harmony_prompt(&game, "p1").contains("当前合计 0 MP"));
    game.harmony.extend([
        card("a", Role::Council),
        card("b", Role::ClassRep),
        card("c", Role::Genius),
    ]);
    game.known_harmony.insert(
        "p1".into(),
        game.harmony.iter().map(|card| card.id.clone()).collect(),
    );
    let known = harmony_prompt(&game, "p1");
    assert!(known.contains("共 3 张，门槛 7 MP"));
    assert!(known.contains("当前合计为 7 MP"));
    let hidden = harmony_prompt(&game, "p2");
    assert!(hidden.contains("公开信息无法确定总 MP"));

    // 同一个位置换成未知的零分牌，他席提示保持一致，原查验者只能看到剩余小计。
    game.harmony[0] = card("d", Role::Home);
    assert_eq!(hidden, harmony_prompt(&game, "p2"));
    assert!(harmony_prompt(&game, "p1").contains("2 张小计 4 MP，另有 1 张未查验"));
    game.harmony.push(card("e", Role::Alien));
    game.known_harmony
        .get_mut("p1")
        .unwrap()
        .extend(["d".into(), "e".into()]);
    assert!(harmony_prompt(&game, "p1").contains("当前合计为 3 MP"));
    let other = view_of(&encode(&game), "p2", ViewerAccess::Player);
    assert!(other.public_state.get("outcome").is_none());
    assert!(other.private_state.get("known_harmony").is_none());
}

#[test]
fn harmony_prompt_reports_the_final_mp_even_when_more_cards_mean_fewer_points() {
    let mut game = board(5);
    game.harmony.extend([
        card("a", Role::Council),
        card("b", Role::ClassRep),
        card("c", Role::Genius),
    ]);
    let mut success = game.clone();
    success.judge(&mut Vec::new());
    assert!(harmony_prompt(&success, "p2").contains("终局合计 7 MP，调和成功"));
    game.harmony.push(card("d", Role::Alien));
    game.judge(&mut Vec::new());
    assert!(harmony_prompt(&game, "p2").contains("终局合计 6 MP，调和失败"));
}

#[test]
fn state_projection_exposes_hand_counts_and_slims_visual_and_empty_fields() {
    let dealt = init(3, 17);
    let play_view = view_of(&dealt.state, "p1", ViewerAccess::Player);
    assert!(play_view.public_state.get("roles").is_none());
    assert_eq!(
        play_view.public_state["hand_counts"],
        json!({"p1": 6, "p2": 6, "p3": 6})
    );
    assert!(play_view.public_state.get("doubt_counts").is_none());
    assert!(play_view.private_state.get("known_harmony").is_none());
    assert!(play_view.private_state.get("tongues").is_none());
    assert!(play_view.private_state.get("peeks").is_none());

    // 正面出牌与质疑、查验调和区后：不含 asset_id 与 known_harmony.card_id，doubt_counts 仅列非零席位。
    let mut custom = board(3);
    custom
        .hands
        .get_mut("p1")
        .unwrap()
        .extend([card("lib", Role::Library), card("keep", Role::Alien)]);
    custom
        .hands
        .get_mut("p2")
        .unwrap()
        .push(card("p2k", Role::Home));
    custom
        .hands
        .get_mut("p3")
        .unwrap()
        .push(card("p3k", Role::Health));
    custom.harmony.push(card("h1", Role::Council));
    custom
        .doubts
        .get_mut("p2")
        .unwrap()
        .push(card("d1", Role::News));
    let out = apply(
        &encode(&custom),
        "p1",
        "face",
        json!({"card_id": "lib"}),
        &mut PanicRng,
    );
    let after = view_of(&out.state, "p1", ViewerAccess::Player);
    assert_eq!(after.public_state["doubt_counts"], json!({"p2": 1}));
    assert_eq!(after.public_state["face_up"][0]["role"], "图书委员");
    assert!(after.public_state["face_up"][0].get("asset_id").is_none());
    assert_eq!(after.private_state["known_harmony"][0]["slot"], 0);
    assert_eq!(after.private_state["known_harmony"][0]["role_no"], Role::Council.number());
    assert!(
        after.private_state["known_harmony"][0]
            .get("card_id")
            .is_none()
    );
}


#[test]
fn room_difficulty_deals_immediately_and_private_numbers_match_the_rules() {
    let prompt = include_str!("../prompts/system_base.j2");
    for (idx, role) in Role::ALL.iter().enumerate() {
        assert_eq!(role.number() as usize, idx + 1);
        assert!(prompt.contains(&format!("{} {}", role.number(), role.name())));
    }
    for difficulty in ["standard", "chaos", "invalid"] {
        let result = BeforeSheWakes.init_game(InitGameInput {
            room_id: "test".into(),
            config: json!({"difficulty":difficulty}),
            players: players(3),
            rng_seed: 10,
        }, &mut Seeded(10));
        if difficulty == "invalid" {
            assert!(result.is_err());
            continue;
        }
        let state = result.unwrap().state;
        assert_eq!(state.phase.name, "play");
        let view = view_of(&state, state.phase.active_speaker_id.as_deref().unwrap(), ViewerAccess::Player);
        assert_eq!(view.public_state["difficulty"], difficulty);
        assert!(!view.allowed_actions.is_empty());
        assert!(view.allowed_actions.iter().all(|a| a.action_type != "choose"));
        let hand = view.private_state["hand"].as_array().unwrap();
        assert!(hand.iter().any(|c| c["role_no"] == Role::Council.number()));
    }
}

#[test]
fn schema_1_3_layout_and_target_options_cover_roles_spectator_and_endgame() {
    let dealt = init(4, 29);
    let active = dealt.state.phase.active_speaker_id.clone().unwrap();
    let active_view = view_of(&dealt.state, &active, ViewerAccess::Player);
    assert_schema_1_3_layout(&active_view);
    let doubt = active_view
        .allowed_actions
        .iter()
        .find(|a| a.action_type == "doubt")
        .expect("出牌阶段应提供 doubt 动作");
    assert_eq!(
        doubt.payload_schema["properties"]["target_id"]["oneOf"],
        json!([
            {"const": "p1", "title": "1号"},
            {"const": "p2", "title": "2号"},
            {"const": "p3", "title": "3号"},
            {"const": "p4", "title": "4号"}
        ])
    );

    // 学级委员待选目标阶段：aim 同时带 give_id 与排除自身的 target_id oneOf，且无 target_selector。
    let mut game = board(3);
    game.hands.get_mut("p1").unwrap().extend([
        card("c1", Role::ClassRep),
        card("c2", Role::Alien),
        card("c3", Role::Home),
    ]);
    game.hands
        .get_mut("p2")
        .unwrap()
        .extend([card("c4", Role::News), card("c5", Role::Health)]);
    game.hands
        .get_mut("p3")
        .unwrap()
        .extend([card("c6", Role::Council), card("c7", Role::Infected)]);
    let waiting = apply(
        &encode(&game),
        "p1",
        "face",
        json!({"card_id": "c1"}),
        &mut PanicRng,
    );
    let aim_view = view_of(&waiting.state, "p1", ViewerAccess::Player);
    assert_schema_1_3_layout(&aim_view);
    let aim = aim_view
        .allowed_actions
        .iter()
        .find(|a| a.action_type == "aim")
        .unwrap();
    assert_eq!(
        aim.payload_schema["properties"]["target_id"]["oneOf"],
        json!([
            {"const": "p2", "title": "2号"},
            {"const": "p3", "title": "3号"}
        ])
    );

    for (id, access, has_drawer) in [
        ("p2", ViewerAccess::Player, true),
        ("guest", ViewerAccess::Spectator, false),
        ("replay", ViewerAccess::AuthorizedReplay, true),
    ] {
        let v = view_of(&waiting.state, id, access);
        assert_schema_1_3_layout(&v);
        assert!(v.allowed_actions.is_empty());
        assert_eq!(
            v.ui_directives
                .iter()
                .any(|d| matches!(d, UiDirective::SecretDrawer { .. })),
            has_drawer
        );
    }

    // 终局阶段：所有视角均为合法布局树且保留公开摘要。
    let mut over = board(3);
    over.hands.get_mut("p1").unwrap().push(card("o1", Role::Home));
    over.hands.get_mut("p2").unwrap().push(card("o2", Role::Culprit));
    over.hands.get_mut("p3").unwrap().push(card("o3", Role::Alien));
    over.judge(&mut Vec::new());
    let over_state = encode(&over);
    for (id, access) in [("p1", ViewerAccess::Player), ("guest", ViewerAccess::Spectator)] {
        let v = view_of(&over_state, id, access);
        assert_schema_1_3_layout(&v);
        assert!(v.allowed_actions.is_empty());
        assert!(v.public_state["summary"].as_str().is_some_and(|s| !s.is_empty()));
    }
}
#[test]
fn only_showdown_reveals_doubt_totals_and_harmony_score() {
    let mut game = board(3);
    for (id, role) in [("p1", Role::Home), ("p2", Role::Culprit), ("p3", Role::Lady)] {
        game.hands.get_mut(id).unwrap().push(card(id, role));
    }
    game.doubts.get_mut("p1").unwrap().push(card("one", Role::Council));
    game.doubts.get_mut("p2").unwrap().extend([card("two", Role::Health), card("three", Role::ClassRep)]);
    game.doubts.get_mut("p3").unwrap().push(card("negative", Role::Alien));
    let before = game.project(viewer("guest", ViewerAccess::Spectator));
    assert!(before.public_state.get("doubt_scores").is_none());
    game.judge(&mut Vec::new());
    let after = game.project(viewer("guest", ViewerAccess::Spectator));
    assert_eq!(after.public_state["doubt_scores"], json!({"p1":3,"p2":3,"p3":0}));
    assert_eq!(after.public_state["outcome"]["imprisoned"], json!(["p1","p2"]));
    assert_eq!(after.public_state["outcome"]["harmony_total"], 0);
    assert_eq!(after.public_state["harmony_need"], harmony_need(3));
}
