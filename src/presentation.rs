//! 《冰冷的她醒来之前》桌面增量演出脚本投影
//!
//! 职责：
//!   1. 仅从引擎按当前查看者权限裁剪后的 `step_events` 派生空间变换与状态原语。
//!   2. 严格区分授权查看者（本人手牌明面、风纪/图书查验明面、感染者拿牌明面）与旁观者（仅牌背或公开信息）。

use alloc::{format, string::String, vec::Vec};
use plugin_sdk::{CueBuilder, PresentationBuilder, abi::*};

use super::{
    cards::{Role, hand_size, harmony_need},
    state::{Board, Difficulty},
};

/// 本步里只发给当前查看者的手牌编号。其他人的脚本里不会出现这个事件。
fn own_card_id<'a>(events: &'a [GameEvent]) -> Option<&'a str> {
    events.iter().find_map(|event| {
        if event.event_type == "card_placed" {
            event.payload["card_id"].as_str()
        } else {
            None
        }
    })
}

/// 授权查验：同一拍把每一张明面牌排开，再投递一条暗屉摘要。
fn push_revealed_cards(
    builder: &mut PresentationBuilder,
    roles: &[&str],
    anchor: BoardAnchor,
    title: &str,
    detail: Option<&str>,
    empty_label: &str,
) {
    if roles.is_empty() {
        builder
            .push(
                CueBuilder::new(MotionKind::Peek)
                    .subject(MotionSubject::asset("back", Some(empty_label.into())))
                    .to(anchor)
                    .face(CardFace::Down)
                    .title(title)
                    .hold_ms(820),
            )
            .next_group();
        return;
    }
    for (index, name) in roles.iter().enumerate() {
        let role = Role::from_name(name);
        let asset = role.map_or("back", Role::asset_id);
        let label = role.map_or_else(|| (*name).into(), |item| item.name().into());
        let mut peek = CueBuilder::new(MotionKind::Peek)
            .subject(MotionSubject::asset(asset, Some(label)))
            .to(anchor.clone())
            .face(CardFace::Up)
            .title(title)
            .hold_ms(820)
            .index(index as u32);
        if index == 0
            && let Some(detail) = detail
        {
            peek = peek.detail(detail);
        }
        builder.push(peek);
    }
    let count = roles.len();
    let note = if count == 1 {
        "记入暗屉".into()
    } else {
        format!("记入暗屉 · {count} 张")
    };
    let first = roles.first().and_then(|name| Role::from_name(name));
    builder
        .next_group()
        .push(
            CueBuilder::new(MotionKind::Deliver)
                .subject(MotionSubject::asset(
                    first.map_or("back", Role::asset_id),
                    Some(note),
                ))
                .from(anchor)
                .to(BoardAnchor::slot("secret_drawer"))
                .face(CardFace::Up),
        )
        .next_group();
}

impl Board {
    /// 基于已裁剪的本步可见事件构造《冰冷的她醒来之前》增量演出脚本。
    pub(super) fn presentation(
        &self,
        viewer: &ViewerContext,
        step_events: &[GameEvent],
    ) -> Option<Presentation> {
        if step_events.is_empty() {
            return None;
        }

        let viewer_id = viewer.viewer_id.as_str();
        let is_player = viewer.access == ViewerAccess::Player && self.has_seat(viewer_id);
        let can_see_private = viewer.access != ViewerAccess::Spectator;
        let last_seq = step_events.last().map_or(0, |event| event.seq);
        let mut builder = PresentationBuilder::new(format!("{last_seq}"));

        let has_council_start = step_events
            .iter()
            .any(|event| event.event_type == "council_declared");
        let has_personal_hand_peek = can_see_private
            && step_events.iter().any(|event| {
                event.event_type == "hand_peeked" && event.payload.get("roles").is_some()
            });
        let has_personal_harmony_peek = can_see_private
            && step_events.iter().any(|event| {
                event.event_type == "harmony_peeked" && event.payload.get("roles").is_some()
            });
        let has_personal_harmony_taken = is_player
            && step_events.iter().any(|event| {
                event.event_type == "harmony_taken"
                    && event.actor_id.as_deref() == Some(viewer_id)
                    && event.payload.get("card_id").is_some()
            });

        let origin_of = |actor: &str| {
            if is_player && actor == viewer_id {
                BoardAnchor::zone("hand")
            } else {
                BoardAnchor::seat(actor)
            }
        };

        // 开局选定难度后统一编排洗牌、发牌与学生会长宣告。
        if has_council_start {
            let mode_label = match self.difficulty {
                Some(Difficulty::Chaos) => "混沌模式 · 分发起始手牌",
                _ => "标准模式 · 分发起始手牌",
            };
            builder
                .push(
                    CueBuilder::new(MotionKind::Phase)
                        .title("对局开始")
                        .detail(mode_label),
                )
                .push(
                    CueBuilder::new(MotionKind::Shuffle)
                        .subject(MotionSubject::asset("back", Some("洗牌".into())))
                        .to(BoardAnchor::pile("harmony")),
                )
                .next_group();

            let dealt_mine: Vec<&GameEvent> = if is_player {
                step_events
                    .iter()
                    .filter(|event| {
                        event.event_type == "card_dealt"
                            && event.actor_id.as_deref() == Some(viewer_id)
                    })
                    .collect()
            } else {
                Vec::new()
            };
            for event in &dealt_mine {
                if let Some(card_id) = event.payload["card_id"].as_str() {
                    let role = event.payload["role"].as_str().and_then(Role::from_name);
                    builder.push(
                        CueBuilder::new(MotionKind::Draw)
                            .subject(MotionSubject::instance(
                                card_id,
                                role.map(|item| item.asset_id().into()),
                                role.map(|item| item.name().into()),
                            ))
                            .from(BoardAnchor::pile("harmony"))
                            .to(BoardAnchor::instance(card_id))
                            .face(CardFace::Up),
                    );
                }
            }
            let each = hand_size(self.player_count()) as u32;
            for seat in &self.seats {
                if is_player && seat.actor_id == viewer_id && !dealt_mine.is_empty() {
                    continue;
                }
                builder.push(
                    CueBuilder::new(MotionKind::Draw)
                        .subject(MotionSubject::stack_item(
                            Some("back".into()),
                            Some("发牌".into()),
                            Some(each),
                        ))
                        .from(BoardAnchor::pile("harmony"))
                        .to(BoardAnchor::seat(&seat.actor_id))
                        .face(CardFace::Down),
                );
            }
            builder.next_group();
        }

        for event in step_events {
            match event.event_type.as_str() {
                "card_dealt" | "card_placed" => {}
                "council_declared" => {
                    if let Some(council) = event.actor_id.as_deref() {
                        let summary = event.payload["summary"]
                            .as_str()
                            .unwrap_or("学生会长持有者先手");
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Focus)
                                    .to(BoardAnchor::seat(council))
                                    .title("学生会长 · 先手")
                                    .detail(summary),
                            )
                            .push(
                                CueBuilder::new(MotionKind::Badge)
                                    .to(BoardAnchor::seat(council))
                                    .result("学生会长"),
                            )
                            .next_group();
                    }
                }
                "harmony_placed" => {
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    let card_id = own_card_id(step_events);
                    let from = card_id
                        .map(BoardAnchor::instance)
                        .unwrap_or_else(|| origin_of(actor));
                    let mut cue = CueBuilder::new(MotionKind::Insert)
                        .from(from)
                        .to(BoardAnchor::pile("harmony"))
                        .face(CardFace::Down);
                    cue = match card_id {
                        Some(card_id) => cue.subject(MotionSubject::instance(
                            card_id,
                            Some("back".into()),
                            Some("放入调和区".into()),
                        )),
                        None => {
                            cue.subject(MotionSubject::asset("back", Some("放入调和区".into())))
                        }
                    };
                    builder
                        .push(cue)
                        .next_group()
                        .push(
                            CueBuilder::new(MotionKind::Float)
                                .to(BoardAnchor::pile("harmony"))
                                .result("调和区 +1 张"),
                        )
                        .next_group();
                }
                "doubt_placed" => {
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    if let Some(target) = event.payload["target_id"].as_str() {
                        let card_id = own_card_id(step_events);
                        let from = card_id
                            .map(BoardAnchor::instance)
                            .unwrap_or_else(|| origin_of(actor));
                        let mut cue = CueBuilder::new(MotionKind::Move)
                            .from(from)
                            .to(BoardAnchor::seat(target))
                            .face(CardFace::Down);
                        cue = match card_id {
                            Some(card_id) => cue.subject(MotionSubject::instance(
                                card_id,
                                Some("back".into()),
                                Some("提出质疑".into()),
                            )),
                            None => {
                                cue.subject(MotionSubject::asset("back", Some("提出质疑".into())))
                            }
                        };
                        builder
                            .push(cue)
                            .next_group()
                            .push(
                                CueBuilder::new(MotionKind::Badge)
                                    .to(BoardAnchor::seat(target))
                                    .result("质疑"),
                            )
                            .next_group();
                    }
                }
                "card_face_up" => {
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    let asset_id = event.payload["asset_id"].as_str().unwrap_or("back");
                    let role_name = event.payload["role"].as_str().map(String::from);
                    let landing = format!("face:{}", self.face_up.len().saturating_sub(1));
                    let card_id = own_card_id(step_events);
                    let from = card_id
                        .map(BoardAnchor::instance)
                        .unwrap_or_else(|| origin_of(actor));
                    let mut cue = CueBuilder::new(MotionKind::Move)
                        .from(from)
                        .to(BoardAnchor::instance(landing))
                        .face(CardFace::Up);
                    cue = match card_id {
                        Some(card_id) => cue.subject(MotionSubject::instance(
                            card_id,
                            Some(asset_id.into()),
                            role_name.clone(),
                        )),
                        None => cue.subject(MotionSubject::asset(asset_id, role_name)),
                    };
                    builder.push(cue);
                    // 秀才和舌头在同一步里翻开，留在同一拍，避免先亮秀才再亮犯人。
                    let with_tongues = asset_id == Role::Genius.asset_id()
                        && can_see_private
                        && step_events.iter().any(|item| item.event_type == "tongue");
                    if !with_tongues {
                        builder.next_group();
                    }

                    match asset_id {
                        "infected" => {
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Badge)
                                        .to(BoardAnchor::seat(actor))
                                        .result("感染潜伏"),
                                )
                                .next_group();
                        }
                        "home" => {
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Swap)
                                        .subject(MotionSubject::asset(
                                            "back",
                                            Some("与调和区换牌".into()),
                                        ))
                                        .from(origin_of(actor))
                                        .to(BoardAnchor::pile("harmony"))
                                        .face(CardFace::Down),
                                )
                                .next_group();
                        }
                        _ => {}
                    }
                }
                "card_stolen" if can_see_private => {
                    if let (Some(from), Some(card_id)) = (
                        event.payload["from"].as_str(),
                        event.payload["card_id"].as_str(),
                    ) {
                        let role = event.payload["role"].as_str().and_then(Role::from_name);
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Move)
                                    .subject(MotionSubject::instance(
                                        card_id,
                                        role.map(|item| item.asset_id().into()),
                                        role.map(|item| item.name().into()),
                                    ))
                                    .from(BoardAnchor::seat(from))
                                    .to(BoardAnchor::instance(card_id))
                                    .face(CardFace::Up),
                            )
                            .next_group();
                    }
                }
                "tongue" if can_see_private => {
                    let first = step_events.iter().find(|item| item.event_type == "tongue");
                    if first.is_none_or(|item| !core::ptr::eq(item, event)) {
                        continue;
                    }
                    let tongues: Vec<_> = step_events
                        .iter()
                        .filter(|item| item.event_type == "tongue")
                        .collect();
                    // 真犯人和假扮成功都只亮犯人牌，并且同一拍翻开。
                    for tongue in &tongues {
                        let Some(target) = tongue.payload["target_id"].as_str() else {
                            continue;
                        };
                        let asset = tongue.payload["asset_id"]
                            .as_str()
                            .unwrap_or(Role::Culprit.asset_id());
                        let label = tongue.payload["role"]
                            .as_str()
                            .unwrap_or(Role::Culprit.name());
                        let mut peek = CueBuilder::new(MotionKind::Peek)
                            .subject(MotionSubject::asset(asset, Some(label.into())))
                            .to(BoardAnchor::seat(target))
                            .face(CardFace::Up)
                            .title("秀才观察")
                            .hold_ms(780);
                        if let Some(summary) = tongue.payload["summary"].as_str() {
                            peek = peek.detail(summary);
                        }
                        builder.push(peek);
                    }
                    builder.next_group();
                    for tongue in &tongues {
                        let Some(target) = tongue.payload["target_id"].as_str() else {
                            continue;
                        };
                        builder.push(
                            CueBuilder::new(MotionKind::Badge)
                                .to(BoardAnchor::seat(target))
                                .result("舌头"),
                        );
                    }
                    builder.next_group();
                    for tongue in &tongues {
                        let Some(target) = tongue.payload["target_id"].as_str() else {
                            continue;
                        };
                        let asset = tongue.payload["asset_id"]
                            .as_str()
                            .unwrap_or(Role::Culprit.asset_id());
                        builder.push(
                            CueBuilder::new(MotionKind::Deliver)
                                .subject(MotionSubject::asset(asset, Some("记入暗屉".into())))
                                .from(BoardAnchor::seat(target))
                                .to(BoardAnchor::slot("secret_drawer"))
                                .face(CardFace::Up),
                        );
                    }
                    builder.next_group();
                }
                "hand_peeked" => {
                    if let Some(roles) = event.payload["roles"].as_array() {
                        if can_see_private && let Some(target) = event.payload["target_id"].as_str()
                        {
                            let names: Vec<&str> =
                                roles.iter().filter_map(|item| item.as_str()).collect();
                            push_revealed_cards(
                                &mut builder,
                                &names,
                                BoardAnchor::seat(target),
                                "风纪查验",
                                event.payload["summary"].as_str(),
                                "空手牌",
                            );
                        }
                    } else if !has_personal_hand_peek {
                        // 非授权查看者仅看到牌背查验，严禁携带明面角色信息。
                        let actor = event.actor_id.as_deref().unwrap_or("");
                        let anchor = if actor.is_empty() {
                            BoardAnchor::zone("played")
                        } else {
                            BoardAnchor::seat(actor)
                        };
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Peek)
                                    .subject(MotionSubject::asset("back", Some("查看手牌".into())))
                                    .to(anchor)
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "harmony_peeked" => {
                    if let Some(roles) = event.payload["roles"].as_array() {
                        if can_see_private {
                            let names: Vec<&str> =
                                roles.iter().filter_map(|item| item.as_str()).collect();
                            push_revealed_cards(
                                &mut builder,
                                &names,
                                BoardAnchor::pile("harmony"),
                                "查看调和区",
                                event.payload["summary"].as_str(),
                                "调和区为空",
                            );
                        }
                    } else if !has_personal_harmony_peek {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Peek)
                                    .subject(MotionSubject::asset(
                                        "back",
                                        Some("查看调和区".into()),
                                    ))
                                    .to(BoardAnchor::pile("harmony"))
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "card_reclaimed" => {
                    if let Some(actor) = event.actor_id.as_deref() {
                        let role = event.payload["role"].as_str().and_then(Role::from_name);
                        let asset = role.map_or("back", Role::asset_id);
                        let label = role.map(|item| item.name().into());
                        let from = event.payload["face_index"]
                            .as_u64()
                            .map(|index| BoardAnchor::instance(format!("face:{index}")))
                            .unwrap_or_else(|| BoardAnchor::zone("played"));
                        let card_id = own_card_id(step_events);
                        let to = card_id
                            .map(BoardAnchor::instance)
                            .unwrap_or_else(|| origin_of(actor));
                        let mut cue = CueBuilder::new(MotionKind::Move)
                            .from(from)
                            .to(to)
                            .face(CardFace::Up);
                        cue = match card_id {
                            Some(card_id) => cue.subject(MotionSubject::instance(
                                card_id,
                                Some(asset.into()),
                                label,
                            )),
                            None => cue.subject(MotionSubject::asset(asset, label)),
                        };
                        builder.push(cue).next_group();
                    }
                }
                "doubt_moved" => {
                    if let (Some(actor), Some(to)) =
                        (event.actor_id.as_deref(), event.payload["to"].as_str())
                    {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Move)
                                    .subject(MotionSubject::asset("back", Some("转移质疑".into())))
                                    .from(BoardAnchor::seat(actor))
                                    .to(BoardAnchor::seat(to))
                                    .face(CardFace::Down),
                            )
                            .next_group()
                            .push(
                                CueBuilder::new(MotionKind::Badge)
                                    .to(BoardAnchor::seat(to))
                                    .result("质疑转移"),
                            )
                            .next_group();
                    }
                }
                "cards_exchanged" => {
                    if let (Some(actor), Some(target)) = (
                        event.actor_id.as_deref(),
                        event.payload["target_id"].as_str(),
                    ) {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Swap)
                                    .subject(MotionSubject::asset("back", Some("交换手牌".into())))
                                    .from(BoardAnchor::seat(actor))
                                    .to(BoardAnchor::seat(target))
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "card_returned" => {
                    if let (Some(actor), Some(target)) = (
                        event.actor_id.as_deref(),
                        event.payload["target_id"].as_str(),
                    ) {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Move)
                                    .subject(MotionSubject::asset("back", Some("交还手牌".into())))
                                    .from(origin_of(actor))
                                    .to(BoardAnchor::seat(target))
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "card_passed" => {
                    if let Some(actor) = event.actor_id.as_deref() {
                        let receiver = self.next_seat(actor);
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Move)
                                    .subject(MotionSubject::asset(
                                        "back",
                                        Some("传给左手边".into()),
                                    ))
                                    .from(origin_of(actor))
                                    .to(BoardAnchor::seat(receiver))
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "harmony_taken" => {
                    let actor = event.actor_id.as_deref().unwrap_or("");
                    if let Some(card_id) = event.payload["card_id"].as_str() {
                        if is_player && actor == viewer_id {
                            let role = event.payload["role"].as_str().and_then(Role::from_name);
                            builder
                                .push(
                                    CueBuilder::new(MotionKind::Draw)
                                        .subject(MotionSubject::instance(
                                            card_id,
                                            role.map(|item| item.asset_id().into()),
                                            role.map(|item| item.name().into()),
                                        ))
                                        .from(BoardAnchor::pile("harmony"))
                                        .to(BoardAnchor::instance(card_id))
                                        .face(CardFace::Up),
                                )
                                .next_group();
                        }
                    } else if !has_personal_harmony_taken && !actor.is_empty() {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Draw)
                                    .subject(MotionSubject::asset(
                                        "back",
                                        Some("拿取调和牌".into()),
                                    ))
                                    .from(BoardAnchor::pile("harmony"))
                                    .to(BoardAnchor::seat(actor))
                                    .face(CardFace::Down),
                            )
                            .next_group();
                    }
                }
                "game_resolved" => {
                    let harmony_ok = event.payload["harmony_ok"].as_bool().unwrap_or(false);
                    let harmony_total = event.payload["harmony_total"].as_i64().unwrap_or(0);
                    let need = harmony_need(self.player_count());
                    let detail = format!(
                        "调和{} · 能力值 {harmony_total}/{need}",
                        if harmony_ok { "成功" } else { "失败" }
                    );
                    builder
                        .push(
                            CueBuilder::new(MotionKind::Phase)
                                .title("真相结算")
                                .detail(detail),
                        )
                        .push(
                            CueBuilder::new(MotionKind::Count)
                                .to(BoardAnchor::pile("harmony"))
                                .count(0, harmony_total)
                                .result(format!("{harmony_total}/{need}")),
                        )
                        .next_group();

                    if let Some(identities) = event.payload["identities"].as_array() {
                        for item in identities {
                            if let (Some(actor_id), Some(asset_id)) =
                                (item["actor_id"].as_str(), item["asset_id"].as_str())
                            {
                                let role_label = item["role"].as_str().map(String::from);
                                builder.push(
                                    CueBuilder::new(MotionKind::Flip)
                                        .subject(MotionSubject::asset(asset_id, role_label))
                                        .to(BoardAnchor::instance(format!("showdown:{actor_id}:0")))
                                        .face(CardFace::Up),
                                );
                            }
                        }
                        builder.next_group();
                    }

                    if let Some(imprisoned) = event.payload["imprisoned"].as_array() {
                        let mut any_jailed = false;
                        for seat_id in imprisoned.iter().filter_map(|item| item.as_str()) {
                            builder.push(
                                CueBuilder::new(MotionKind::Eliminate)
                                    .to(BoardAnchor::seat(seat_id))
                                    .result("监禁"),
                            );
                            any_jailed = true;
                        }
                        if any_jailed {
                            builder.next_group();
                        }
                    }

                    if let Some(outcome) = &self.outcome
                        && let Some(first) = outcome.winner_ids.first()
                    {
                        builder
                            .push(
                                CueBuilder::new(MotionKind::Focus)
                                    .to(BoardAnchor::seat(first))
                                    .title("终局结果")
                                    .detail(&outcome.summary),
                            )
                            .next_group();
                    }
                }
                _ => {}
            }
        }

        builder.build()
    }
}
