//! Propose a logical link between two free jambs of a measured opening.
//! Unlike a cut, this is not part of a host axis or the placement graph.
//! Keep the aperture as drawn, including small transverse drafting offsets.
use super::*;

struct Jamb<'a> {
    node: &'a str,
    body: &'a Body<'a>,
    host: &'a str,
    tip: Point,
}

impl Jamb<'_> {
    fn record(&self) -> Value {
        json!({"materialNodeId":self.node, "wallId":self.body.id, "hostId":self.host,
               "tip":self.tip, "thickness":self.body.width, "sourceIds":self.body.sources})
    }
}

struct Context<'a> {
    data: &'a Evidence<'a>,
    hosts: BTreeMap<&'a str, &'a str>,
    cuts: &'a [Cut<'a>],
    openings: &'a [Value],
    tiles: Vec<[Point; 4]>,
}

struct Link<'a> {
    nodes: [&'a str; 2],
    outline: [Point; 4],
    value: Value,
}

impl<'a> Context<'a> {
    fn jamb(&self, at: Point, away: Point, reach: f64, sources: &[&str]) -> Option<Jamb<'a>> {
        // Count every nearby node before filtering. A second, even unsupported,
        // node can mean an intersecting return or a second possible owner.
        let mut local = self
            .data
            .nodes
            .iter()
            .filter(|(_, p)| p.distance(at) <= reach * 1e-4);
        let (&node, position) = local.next()?;
        if local.next().is_some() || self.data.degree.get(node) != Some(&1) {
            return None;
        }
        let owner = self.data.material.get(node)?;
        if owner.len() != 1 {
            return None;
        }
        let id = owner.first()?;
        let body = &self.data.stock[*self.data.bodies.get(id)?];
        let axis = body.axis.ordered(away);
        let tolerance = body.width * 1e-4;
        if axis.0.distance(at) > tolerance
            || position.distance(at) > tolerance
            || position.distance(axis.0) > EPS
            || axis.0.distance(axis.1) < 0.75 * body.width
            || axis.u().cross(away).abs() > ROUND
            || !body.sources.iter().any(|s| sources.contains(s))
        {
            return None;
        }
        Some(Jamb {
            node,
            body,
            host: self.hosts.get(id)?,
            tip: axis.0,
        })
    }

    fn propose(&self, o: &Value) -> Option<Link<'a>> {
        let id = o["id"].as_str()?;
        // These observations are source-replayed by the native scan validator.
        // A review link must never replace or contradict an existing association.
        if !matches!(
            (o["kind"].as_str()?, o["evidence"].as_str()?),
            ("Door", "BoxedLeafSwing") | ("Window", "RecessedGlazingFrame")
        ) || !o["placementHostWallIds"].as_array()?.is_empty()
            || !o["hostWallIds"].as_array()?.is_empty()
            || o["hostWallId"] != ""
            || self.data.thresholds.contains_key(id)
            || o.get("placementThreshold").is_some()
            || o["recessedFrameAssembly"]["includesSidePanel"] == true
        {
            return None;
        }
        let sources = ids(&o["sourceIds"])?;
        let axis = Axis::read(o)?;
        let length = axis.0.distance(axis.1);
        let u = axis.u();
        let a = self.jamb(axis.0, u * -1., length, &sources)?;
        let b = self.jamb(axis.1, u, length, &sources)?;
        let depth = a.body.width.min(b.body.width);
        let max_depth = a.body.width.max(b.body.width);
        if a.node == b.node
            || a.host == b.host
            || max_depth - depth > 0.001 * depth
            || length < 1.5 * max_depth
        {
            return None;
        }
        let face = |j: &Jamb| {
            let offset = u.cross(j.tip - axis.0);
            (offset - j.body.width * 0.5, offset + j.body.width * 0.5)
        };
        let ((a0, a1), (b0, b1)) = (face(&a), face(&b));
        let common = a1.min(b1) - a0.max(b0);
        let v = Point::new(-u.y, u.x);
        // Bound both faces, including any offset. Corner stock, extra layers
        // and the owners themselves must stay out of the open interval.
        let lo = v * a0.min(b0);
        let hi = v * a1.max(b1);
        let outline = [axis.0 + lo, axis.1 + lo, axis.1 + hi, axis.0 + hi];
        if self
            .data
            .stock
            .iter()
            .any(|b| intersects(&outline, &b.axis.rect(b.width)))
            || self.data.footprints.iter().any(|p| intersects(&outline, p))
            || self.tiles.iter().any(|p| intersects(&outline, p))
            || self.cuts.iter().any(|c| intersects(&outline, &c.outline))
        {
            return None;
        }
        for other in self.openings {
            if std::ptr::eq(o, other) {
                continue;
            }
            for span in std::iter::once(other).chain(other.get("placementThreshold")) {
                let line = Axis::read(span)?;
                // Project the other observation onto the aperture axes. Even a
                // zero-width swing axis in the interior is a competing claim.
                let [s, t] = [line.0 - axis.0, line.1 - axis.0];
                if s.dot(u).max(t.dot(u)) > EPS
                    && s.dot(u).min(t.dot(u)) < length - EPS
                    && u.cross(s).max(u.cross(t)) > a0.min(b0) + EPS
                    && u.cross(s).min(u.cross(t)) < a1.max(b1) - EPS
                {
                    return None;
                }
            }
        }
        Some(Link {
            nodes: [a.node, b.node],
            outline,
            value: json!({
                "openingId":id,"kind":o["kind"],"operation":o["operation"],
                "start":axis.0,"end":axis.1,"width":length,"commonDepth":common,
                "jambs":[a.record(),b.record()],"supportSourceIds":sources,
                "requiresReview":true,"contributesWallMaterial":false
            }),
        })
    }
}

pub(super) fn append(page: &Value, data: &Evidence, cuts: &[Cut], result: &mut Value, work: usize) {
    let openings = rows(&page["openings"]);
    let graph = &page["wallGraph"];
    let edges = rows(&graph["edges"]);
    let tiles = rows(&page["materialTiles"]);
    if data.incomplete
        || data.stock.is_empty()
        || openings.len() > 256
        || edges.len() > 4096
        || edges.iter().any(|e| {
            ["startNodeId", "endNodeId"]
                .iter()
                .any(|k| e[*k].as_str().is_none_or(|id| !data.nodes.contains_key(id)))
        })
        || data.nodes.len() != rows(&graph["nodes"]).len()
        || data.bodies.len() != data.stock.len()
    {
        return;
    }
    let missing = rows(&result["unresolved"])
        .iter()
        .filter(|r| r["reason"] == "no_placement_hosts" && r.get("pairedAttachmentId").is_none())
        .filter_map(|r| r["openingId"].as_str())
        .collect::<BTreeSet<_>>();
    let cost = data
        .stock
        .len()
        .saturating_add(data.footprint_cost)
        .saturating_add(tiles.len())
        .saturating_add(data.nodes.len().saturating_mul(2))
        .saturating_add(openings.len().saturating_mul(4));
    if missing.is_empty() || missing.len().saturating_mul(cost) > work {
        return;
    }
    let mut ctx = Context {
        data,
        hosts: BTreeMap::new(),
        cuts,
        openings,
        tiles: Vec::new(),
    };
    for tile in tiles {
        let [a, b, c, d] = rows(&tile["outline"]) else {
            return;
        };
        let [Some(a), Some(b), Some(c), Some(d)] = [a, b, c, d].map(point) else {
            return;
        };
        ctx.tiles.push([a, b, c, d]);
    }
    for h in rows(&result["hosts"]) {
        let Some(host) = h["id"].as_str() else { return };
        for id in ids(&h["wallIds"]).unwrap_or_default() {
            if ctx.hosts.insert(id, host).is_some() {
                return;
            }
        }
    }
    let links = openings
        .iter()
        .filter(|o| o["id"].as_str().is_some_and(|id| missing.contains(id)))
        .filter_map(|o| ctx.propose(o))
        .collect::<Vec<_>>();
    let accepted = links
        .iter()
        .filter(|p| {
            !links.iter().any(|q| {
                !std::ptr::eq(*p, q)
                    && (p.nodes.iter().any(|n| q.nodes.contains(n))
                        || intersects(&p.outline, &q.outline))
            })
        })
        .map(|p| p.value.clone())
        .collect::<Vec<_>>();
    if !accepted.is_empty() {
        result["reviewJambLinks"] = Value::Array(accepted)
    }
}
