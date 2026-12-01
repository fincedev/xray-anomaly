use super::{LevelChangerVolume, LevelTransitionManager, canonical_level_name};
use crate::{alife_manager::AlifeManager, world_loader::LoadedWorld};
use std::collections::{BTreeMap, BTreeSet};
use xray_formats::ai_graph::GameGraph;
use xray_formats::scop::{ScopAlifeKind, classify_alife_section};
use xray_formats::spawns::{
    AlifeLevelChangerState, AlifeSpaceRestrictorState, PatrolPath, ServerShapeDef,
};
use xray_formats::vfs_bridge::{load_all_spawn_from_vfs, load_ltx_tree_from_vfs};
use xray_formats::weather::parse_ltx_str;
use xray_vfs::VirtualFileSystem;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct RejectPosition {
    pub feet: [f32; 3],
    pub pitch_yaw: Option<[f32; 2]>,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Invitation {
    pub enabled: bool,
    pub hint: String,
    pub scripted: bool,
    pub reject: Option<RejectPosition>,
}

impl Default for Invitation {
    fn default() -> Self {
        Self {
            enabled: true,
            hint: "level_changer_invitation".to_owned(),
            scripted: false,
            reject: None,
        }
    }
}

fn vertex_level(graph: &GameGraph, id: u16) -> Option<&str> {
    let vertex = graph.vertices.get(usize::from(id))?;
    graph
        .header
        .levels
        .iter()
        .find(|level| level.id == vertex.level_id)
        .map(|level| level.name.as_str())
}

fn reject_transform(path: &PatrolPath, face_next_point: bool) -> Option<RejectPosition> {
    let first = path.points.first()?.pos;
    let pitch_yaw = if face_next_point {
        let next = path.points.get(1)?.pos;
        let [dx, dy, dz] = std::array::from_fn(|axis| next[axis] - first[axis]);
        Some([dy.atan2(dx.hypot(dz)), dx.atan2(dz)])
    } else {
        None
    };
    Some(RejectPosition {
        feet: first,
        pitch_yaw,
    })
}

fn native_invitation(client_data: &[u8], path: Option<&PatrolPath>) -> Invitation {
    let mut invitation = Invitation {
        reject: path.and_then(|path| reject_transform(path, true)),
        ..Invitation::default()
    };
    // CLevelChanger::save writes an invitation string and an enabled byte
    // before the script binder's own save data.
    if let Some(end) = client_data.iter().position(|&byte| byte == 0)
        && let (Ok(hint), Some(&enabled @ (0 | 1))) = (
            std::str::from_utf8(&client_data[..end]),
            client_data.get(end + 1),
        )
    {
        invitation.enabled = enabled != 0;
        if !hint.is_empty() {
            invitation.hint = hint.to_owned();
        }
    }
    invitation
}

impl LevelTransitionManager {
    pub(super) fn discover_authored_changers(
        &mut self,
        world: Option<&LoadedWorld>,
        alife: Option<&AlifeManager>,
        vfs: Option<&VirtualFileSystem>,
    ) {
        let spawn_name = alife.map_or("all", |mgr| mgr.spawn_name.as_str());
        let authored = vfs.and_then(|vfs| load_all_spawn_from_vfs(vfs, spawn_name).ok());
        let graph = alife
            .and_then(|mgr| mgr.game_graph.as_ref())
            .or_else(|| authored.as_ref().map(|spawn| &spawn.game_graph));
        let local_game = world.and_then(|world| world.level_game.as_ref());
        let path = |name: &str| {
            authored
                .as_ref()
                .and_then(|spawn| spawn.find_patrol_path(name))
                .or_else(|| local_game.and_then(|game| game.find_patrol_path(name)))
        };
        let level_spawn = world.and_then(|world| world.level_spawn.as_ref());
        let level = &self.current_level;
        let level_id = graph.and_then(|graph| {
            graph
                .header
                .levels
                .iter()
                .find(|info| canonical_level_name(&info.name) == *level)
                .map(|info| info.id)
        });
        let on_level = |vertex: u16| {
            graph
                .and_then(|graph| graph.vertices.get(usize::from(vertex)))
                .is_some_and(|vertex| Some(vertex.level_id) == level_id)
        };

        // The save holds entities for the entire Zone. CLevelChanger only
        // receives contacts on the loaded level.
        let saved = alife
            .into_iter()
            .flat_map(|mgr| mgr.entities.values())
            .filter(|entity| on_level(entity.game_vertex_id))
            .filter_map(|entity| Some((entity.id, &entity.source_scop.as_ref()?.spawn)));
        let compiled = authored
            .iter()
            .flat_map(|spawn| &spawn.spawns)
            .map(|vertex| (vertex.spawn_id, &vertex.spawn))
            .filter(|(_, packet)| {
                matches!(
                    classify_alife_section(packet.id, &packet.section),
                    ScopAlifeKind::LevelChanger | ScopAlifeKind::SpaceRestrictor
                ) && packet
                    .decode_alife_state()
                    .is_ok_and(|state| on_level(state.game_vertex_id))
            });
        let local = level_spawn
            .into_iter()
            .flat_map(|spawn| &spawn.spawns)
            .map(|packet| (packet.id, packet));
        let mut restrictors = Vec::new();
        let mut native_reject_paths = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (id, packet) in saved.chain(compiled).chain(local) {
            let kind = classify_alife_section(id, &packet.section);
            if !matches!(
                kind,
                ScopAlifeKind::LevelChanger | ScopAlifeKind::SpaceRestrictor
            ) {
                continue;
            }
            if !seen.insert((
                kind == ScopAlifeKind::LevelChanger,
                packet.name_replace.as_str(),
                packet.name_replace.is_empty().then_some(id),
            )) {
                continue;
            }
            if kind == ScopAlifeKind::LevelChanger {
                let Ok(mut state) =
                    AlifeLevelChangerState::parse(packet.version, &packet.state_payload)
                else {
                    continue;
                };
                if let Some(destination) =
                    graph.and_then(|graph| vertex_level(graph, state.next_graph_vertex))
                {
                    state.level_to_change = destination.to_owned();
                }
                let Some(volume) = LevelChangerVolume::from_alife_state(
                    id,
                    packet.name_replace.clone(),
                    level,
                    packet.position,
                    &state,
                ) else {
                    continue;
                };
                let custom = parse_ltx_str(&state.restrictor.alife.custom_data);
                let reject_path = custom.read_str("pt_move_if_reject", "path");
                if let Some(name) = reject_path {
                    native_reject_paths.insert(id, name.to_owned());
                }
                self.invitations.insert(
                    id,
                    native_invitation(&packet.client_data, reject_path.and_then(&path)),
                );
                self.changers.push(volume);
            } else if let Ok(state) =
                AlifeSpaceRestrictorState::parse(packet.version, &packet.state_payload)
            {
                let custom = parse_ltx_str(&state.alife.custom_data);
                if custom.read_str("logic", "cfg").is_some_and(|cfg| {
                    cfg.replace('/', "\\")
                        .eq_ignore_ascii_case("scripts\\sr_teleport_logic.ltx")
                }) {
                    let section = custom
                        .read_str("story_object", "story_id")
                        .unwrap_or(&packet.name_replace)
                        .to_owned();
                    restrictors.push((packet.position, state.shapes, section));
                }
            }
        }

        let Some(routes) = vfs.and_then(|vfs| {
            load_ltx_tree_from_vfs(vfs, "configs/sr_teleport_sections.ltx", &[]).ok()
        }) else {
            return;
        };
        for (origin, shapes, section) in restrictors {
            let Some(drop) = routes
                .read_str(&section, "path")
                .and_then(&path)
                .and_then(|path| path.points.first())
            else {
                continue;
            };
            let reject = routes.read_str(&section, "reject_path");
            let mut destinations = self.changers.iter().enumerate().filter(|(_, changer)| {
                changer.silent_mode
                    && (changer.contains_point(drop.pos)
                        || changer.contains_point([drop.pos[0], drop.pos[1] + 0.9, drop.pos[2]]))
            });
            // The scripted Yes action moves the actor to the drop waypoint
            // inside this silent changer, which supplies the real destination.
            let paired = destinations.clone().find(|(_, changer)| {
                reject.is_some_and(|reject| {
                    native_reject_paths
                        .get(&changer.entity_id)
                        .is_some_and(|name| name == reject)
                })
            });
            let index = if let Some((index, _)) = paired {
                index
            } else {
                let Some((index, _)) = destinations.next() else {
                    continue;
                };
                if destinations.next().is_some() {
                    continue;
                }
                index
            };
            let changer = &mut self.changers[index];
            let offset: [f32; 3] = std::array::from_fn(|i| origin[i] - changer.origin[i]);
            changer.silent_mode = false;
            changer.shapes.extend(shapes.into_iter().map(|mut shape| {
                match &mut shape {
                    ServerShapeDef::Sphere { center, .. } => {
                        for i in 0..3 {
                            center[i] += offset[i];
                        }
                    }
                    ServerShapeDef::Box(matrix) => {
                        for i in 0..3 {
                            matrix[9 + i] += offset[i];
                        }
                    }
                }
                shape
            }));
            self.invitations.insert(
                changer.entity_id,
                Invitation {
                    enabled: !routes
                        .read_str(&section, "enable")
                        .is_some_and(|enabled| enabled == "false"),
                    hint: routes.read_str(&section, "hint").unwrap_or("").to_owned(),
                    scripted: true,
                    reject: reject
                        .and_then(&path)
                        .and_then(|path| reject_transform(path, false)),
                },
            );
        }
    }
}
