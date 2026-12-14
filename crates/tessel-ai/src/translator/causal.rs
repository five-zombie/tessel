//! MCP & Direct AI translator handlers for Phase M3 (`§2.4` Causal Graph, Multi-Hop & Dirty Propagation):
//! - `scene_causal_trace`: multi-hop `in`/`out`/`both` traversal or whole-graph summary
//! - `scene_causal_impact`: causal dirty propagation, blast radius, cycle check & command lineage

use serde_json::{json, Value};
use tessel_core::math::{
    extract_command_lineage, CausalEntityId, CausalGraph, CausalRelation, TraversalDirection,
    MAX_CAUSAL_HOPS,
};
use tessel_core::{HistoryStack, NodeId, SceneState};

use super::helpers::{
    parse_opt_bool_default, parse_opt_str, parse_opt_usize, resolve_optional_single_node_id,
};
use crate::error::AiError;

fn parse_relation_filter(args: &Value) -> Result<Option<Vec<CausalRelation>>, AiError> {
    let Some(raw) = args.get("relations").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = raw.as_array().ok_or_else(|| {
        AiError::InvalidArguments("'relations' must be an array of relation strings".into())
    })?;
    let mut out = Vec::with_capacity(arr.len());
    for (i, item) in arr.iter().enumerate() {
        let s = item.as_str().ok_or_else(|| {
            AiError::InvalidArguments(format!("'relations[{i}]' must be a string"))
        })?;
        let rel = CausalRelation::parse(s).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported relation '{s}'; expected contains_group|contains_object|uses_material|instances_prefab|attached_to_bone|projects_onto|illuminates|depends_on"
            ))
        })?;
        out.push(rel);
    }
    Ok(Some(out))
}

fn resolve_single_entity(
    args: &Value,
    scene: &SceneState,
) -> Result<Option<CausalEntityId>, AiError> {
    if let Some(raw) = parse_opt_str(args, "entity")? {
        let ent = CausalEntityId::parse_key(raw).map_err(|_| {
            AiError::InvalidArguments(format!(
                "invalid 'entity' key '{raw}'; expected node:<id>, material:<1..255>, bone:<id>, main_group:<path>, child_group:<path>, prefab:<name>, or decal_texture:<id>"
            ))
        })?;
        return Ok(Some(ent));
    }
    if let Some(nid) = resolve_optional_single_node_id(args, "node_id", "node_name", scene)? {
        return Ok(Some(CausalEntityId::Node(nid)));
    }
    Ok(None)
}

fn resolve_source_entities(
    args: &Value,
    scene: &SceneState,
) -> Result<Vec<CausalEntityId>, AiError> {
    let mut out = Vec::new();
    if let Some(single) = resolve_single_entity(args, scene)? {
        out.push(single);
    }
    if let Some(arr) = args.get("entities").filter(|v| !v.is_null()) {
        let items = arr.as_array().ok_or_else(|| {
            AiError::InvalidArguments("'entities' must be an array of entity key strings".into())
        })?;
        for (i, item) in items.iter().enumerate() {
            let s = item.as_str().ok_or_else(|| {
                AiError::InvalidArguments(format!("'entities[{i}]' must be a string"))
            })?;
            let ent = CausalEntityId::parse_key(s).map_err(|_| {
                AiError::InvalidArguments(format!("invalid 'entities[{i}]' key '{s}'"))
            })?;
            out.push(ent);
        }
    }
    if let Some(arr) = args.get("node_ids").filter(|v| !v.is_null()) {
        let items = arr.as_array().ok_or_else(|| {
            AiError::InvalidArguments("'node_ids' must be an array of positive integers".into())
        })?;
        for (i, item) in items.iter().enumerate() {
            let id = item.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                AiError::InvalidArguments(format!("'node_ids[{i}]' must be an integer >= 1"))
            })?;
            out.push(CausalEntityId::Node(NodeId(id)));
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

pub(super) fn execute_causal_trace(args: &Value, scene: &SceneState) -> Result<Value, AiError> {
    let direction = match parse_opt_str(args, "direction")? {
        None => TraversalDirection::Both,
        Some(raw) => TraversalDirection::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unsupported 'direction' '{raw}'; expected 'in', 'out', or 'both'"
            ))
        })?,
    };
    let max_hops = parse_opt_usize(args, "max_hops", 2)?;
    if !(1..=MAX_CAUSAL_HOPS).contains(&max_hops) {
        return Err(AiError::InvalidArguments(format!(
            "'max_hops' must be in 1..={MAX_CAUSAL_HOPS}"
        )));
    }
    let relations = parse_relation_filter(args)?;
    let graph = CausalGraph::from_scene(scene);
    let cycles = graph.detect_cycles();

    let Some(target) = resolve_single_entity(args, scene)? else {
        // Whole-scene compact causal graph summary when no target is supplied.
        let entities: Vec<Value> = graph
            .entities()
            .map(|(id, label)| {
                json!({
                    "entity": id.to_key_string(),
                    "label": label,
                })
            })
            .collect();
        let edges: Vec<Value> = graph
            .all_edges()
            .into_iter()
            .filter(|e| {
                relations
                    .as_ref()
                    .is_none_or(|list| list.is_empty() || list.contains(&e.relation))
            })
            .map(|e| {
                json!({
                    "from": e.from.to_key_string(),
                    "to": e.to.to_key_string(),
                    "relation": e.relation.as_str(),
                })
            })
            .collect();
        return Ok(json!({
            "ok": true,
            "mode": "summary",
            "total_graph_nodes": graph.entity_count(),
            "total_graph_edges": graph.edge_count(),
            "has_cycles": !cycles.is_empty(),
            "nodes": entities,
            "edges": edges,
        }));
    };

    if !graph.contains_entity(&target) {
        return Err(AiError::InvalidArguments(format!(
            "entity '{}' was not found in the current scene causal graph",
            target.to_key_string()
        )));
    }

    let trace = graph.trace(&target, direction, max_hops, relations.as_deref())?;
    let nodes_json: Vec<Value> = trace
        .nodes
        .iter()
        .map(|n| {
            json!({
                "entity": n.entity.to_key_string(),
                "label": n.label,
                "hop": n.hop,
                "via": n.via,
            })
        })
        .collect();
    let edges_json: Vec<Value> = trace
        .edges
        .iter()
        .map(|e| {
            json!({
                "from": e.from.to_key_string(),
                "to": e.to.to_key_string(),
                "relation": e.relation.as_str(),
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "mode": "trace",
        "center": trace.center.to_key_string(),
        "direction": trace.direction.as_str(),
        "max_hops": trace.max_hops,
        "truncated": trace.truncated,
        "total_graph_nodes": graph.entity_count(),
        "total_graph_edges": graph.edge_count(),
        "has_cycles": !cycles.is_empty(),
        "nodes": nodes_json,
        "edges": edges_json,
    }))
}

pub(super) fn execute_causal_impact(
    args: &Value,
    scene: &SceneState,
    history: &HistoryStack,
) -> Result<Value, AiError> {
    let sources = resolve_source_entities(args, scene)?;
    if sources.is_empty() {
        return Err(AiError::InvalidArguments(
            "missing target: provide 'node_id', 'node_name', 'node_ids', 'entity', or 'entities'"
                .into(),
        ));
    }
    let max_hops = parse_opt_usize(args, "max_hops", MAX_CAUSAL_HOPS)?;
    if !(1..=MAX_CAUSAL_HOPS).contains(&max_hops) {
        return Err(AiError::InvalidArguments(format!(
            "'max_hops' must be in 1..={MAX_CAUSAL_HOPS}"
        )));
    }
    let include_lineage = parse_opt_bool_default(args, "include_lineage", true)?;

    let graph = CausalGraph::from_scene(scene);
    for src in &sources {
        if !graph.contains_entity(src) {
            return Err(AiError::InvalidArguments(format!(
                "source entity '{}' was not found in the current scene causal graph",
                src.to_key_string()
            )));
        }
    }

    let report = graph.propagate_dirty(&sources, Some(max_hops), Some(scene))?;
    let lineage_json: Vec<Value> = if include_lineage {
        let filter = if sources.len() == 1 {
            Some(&sources[0])
        } else {
            None
        };
        extract_command_lineage(history, filter)
            .into_iter()
            .map(|entry| {
                json!({
                    "history_index": entry.history_index,
                    "command_kind": entry.command_kind,
                    "entities": entry
                        .entities
                        .iter()
                        .map(CausalEntityId::to_key_string)
                        .collect::<Vec<_>>(),
                })
            })
            .collect()
    } else {
        Vec::new()
    };

    Ok(json!({
        "ok": true,
        "sources": report.sources.iter().map(CausalEntityId::to_key_string).collect::<Vec<_>>(),
        "impacted_entities": report.impacted_entities.iter().map(CausalEntityId::to_key_string).collect::<Vec<_>>(),
        "dirty_nodes": report.dirty_nodes.iter().map(|id| id.0).collect::<Vec<_>>(),
        "dirty_groups": report.dirty_groups,
        "dirty_lights": report.dirty_lights.iter().map(|id| id.0).collect::<Vec<_>>(),
        "dirty_decals": report.dirty_decals.iter().map(|id| id.0).collect::<Vec<_>>(),
        "topological_order": report.topological_order.iter().map(CausalEntityId::to_key_string).collect::<Vec<_>>(),
        "has_cycles": report.has_cycles,
        "cycles": report
            .cycles
            .iter()
            .map(|cyc| cyc.iter().map(CausalEntityId::to_key_string).collect::<Vec<_>>())
            .collect::<Vec<_>>(),
        "lineage": lineage_json,
    }))
}
