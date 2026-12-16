//! CPU camera depth map for paint visibility (no GPU readback needed).
//!
//! Stores linear view depth per pixel. Perspective-correct interpolation: `depth/w` and `1/w`
//! are screen-linear for both perspective and orthographic projections.

use std::sync::Arc;

use glam::{Vec2, Vec3};
use parking_lot::Mutex;
use subcraft_mesh::Mesh;

use crate::camera::Camera;

pub struct DepthMap {
    pub width: u32,
    pub height: u32,
    /// Linear view depth; `f32::INFINITY` where nothing was rasterized.
    pub depth: Vec<f32>,
    /// Constant part of the visibility bias (object units).
    pub bias: f32,
}

impl DepthMap {
    /// Rasterize every triangle of `mesh` (all texture sets occlude).
    pub fn render(mesh: &Mesh, camera: &Camera) -> Self {
        let (w, h) = (camera.viewport[0].max(1), camera.viewport[1].max(1));
        let mut depth = vec![f32::INFINITY; (w * h) as usize];
        let vp = camera.view_proj();
        for t in 0..mesh.triangle_count() {
            let p = mesh.tri_positions(t);
            let clip = p.map(|v| vp * v.extend(1.0));
            if clip.iter().any(|c| c.w <= 1e-6 || c.z < 0.0) {
                continue; // crosses the near plane or the eye: skipped (no clipping)
            }
            let s = clip.map(|c| camera.ndc_to_screen(Vec2::new(c.x / c.w, c.y / c.w)));
            let inv_w = clip.map(|c| 1.0 / c.w);
            let d_w = [camera.view_depth(p[0]) * inv_w[0], camera.view_depth(p[1]) * inv_w[1], camera.view_depth(p[2]) * inv_w[2]];
            let area = (s[1] - s[0]).perp_dot(s[2] - s[0]);
            if area.abs() < 1e-9 {
                continue;
            }
            let min = s[0].min(s[1]).min(s[2]);
            let max = s[0].max(s[1]).max(s[2]);
            let x0 = (min.x - 0.5).ceil().max(0.0) as u32;
            let y0 = (min.y - 0.5).ceil().max(0.0) as u32;
            let x1 = ((max.x - 0.5).floor() as i64).min(w as i64 - 1);
            let y1 = ((max.y - 0.5).floor() as i64).min(h as i64 - 1);
            if x1 < x0 as i64 || y1 < y0 as i64 {
                continue;
            }
            for y in y0..=y1 as u32 {
                for x in x0..=x1 as u32 {
                    let q = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let b0 = (s[2] - s[1]).perp_dot(q - s[1]) / area;
                    let b1 = (s[0] - s[2]).perp_dot(q - s[2]) / area;
                    let b2 = 1.0 - b0 - b1;
                    if b0 < 0.0 || b1 < 0.0 || b2 < 0.0 {
                        continue;
                    }
                    let iw = b0 * inv_w[0] + b1 * inv_w[1] + b2 * inv_w[2];
                    let d = (b0 * d_w[0] + b1 * d_w[1] + b2 * d_w[2]) / iw;
                    let o = (y * w + x) as usize;
                    if d < depth[o] {
                        depth[o] = d;
                    }
                }
            }
        }
        Self { width: w, height: h, depth, bias: 1e-5 * mesh.bounds.diagonal().max(1e-6) }
    }

    #[inline]
    fn at(&self, x: i64, y: i64) -> f32 {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            return f32::INFINITY;
        }
        self.depth[(y as u32 * self.width + x as u32) as usize]
    }

    /// True if surface point `p` with geometric normal `n` is not hidden behind other geometry.
    /// Points outside the viewport are never visible. Each pixel around the projection stores
    /// the nearest surface depth; the sample's own tangent plane is projected to that pixel
    /// center so a thin layer behind the painted surface is not let through by a slope-sized
    /// tolerance (the old slope margin was wider than real thin-shell gaps at grazing angles,
    /// painting hidden ear/back layers through the front). A small constant bias covers float
    /// and crease precision only.
    pub fn visible(&self, camera: &Camera, p: Vec3, n: Vec3) -> bool {
        let Some(s) = camera.project(p) else { return false };
        if s.x < 0.0 || s.y < 0.0 || s.x >= self.width as f32 || s.y >= self.height as f32 {
            return false;
        }
        let (fx, fy) = ((s.x - 0.5).floor() as i64, (s.y - 0.5).floor() as i64);
        let pv = camera.view.transform_point3(p);
        let nv = camera.view.transform_vector3(n);
        let c = nv.dot(pv);
        let ortho = camera.is_orthographic();
        let inv_fx = 1.0 / camera.proj.x_axis.x;
        let inv_fy = 1.0 / camera.proj.y_axis.y;
        let (w, h) = (self.width as f32, self.height as f32);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let (x, y) = (fx + dx, fy + dy);
            let depth = self.at(x, y);
            if depth.is_infinite() {
                continue;
            }
            let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
            let plane_depth = if ortho {
                let xv = 2.0 * (qx / w - 0.5) * inv_fx;
                let yv = 2.0 * (0.5 - qy / h) * inv_fy;
                if nv.z.abs() < 1e-9 { continue; }
                (nv.x * xv + nv.y * yv - c) / nv.z
            } else {
                let kx = 2.0 * (qx / w - 0.5) * inv_fx;
                let ky = 2.0 * (0.5 - qy / h) * inv_fy;
                let denom = nv.x * kx + nv.y * ky - nv.z;
                if denom.abs() < 1e-12 { continue; }
                c / denom
            };
            if plane_depth.is_finite() && depth < plane_depth - self.bias {
                return false;
            }
        }
        // A sample whose 2×2 neighborhood has no geometry at all is on a sub-pixel sliver;
        // keep it paintable (the old map treated empty neighborhoods as visible).
        true
    }
}

/// Depth maps cached per camera; a camera change renders a new map. Holds a few entries so the
/// mirrored cameras of symmetry painting stay cached alongside the main one.
pub struct DepthCache {
    entries: Mutex<Vec<(Camera, Arc<DepthMap>)>>,
}

const CACHE_ENTRIES: usize = 8;

impl Default for DepthCache {
    fn default() -> Self {
        Self::new()
    }
}

impl DepthCache {
    pub fn new() -> Self {
        Self { entries: Mutex::new(Vec::new()) }
    }

    pub fn get(&self, mesh: &Mesh, camera: &Camera) -> Arc<DepthMap> {
        let mut e = self.entries.lock();
        if let Some(pos) = e.iter().position(|(c, _)| c == camera) {
            let entry = e.remove(pos);
            let map = entry.1.clone();
            e.push(entry);
            return map;
        }
        let map = Arc::new(DepthMap::render(mesh, camera));
        if e.len() >= CACHE_ENTRIES {
            e.remove(0);
        }
        e.push((*camera, map.clone()));
        map
    }

    /// Depth maps for every camera of a stroke (view + symmetry copies). Missing maps render in
    /// parallel; the cache grows to hold all of them so radial copies stay cached for the whole
    /// stroke, and shrinks back to the default size on the next smaller request.
    pub fn get_all(&self, mesh: &Mesh, cameras: &[Camera]) -> Vec<Arc<DepthMap>> {
        use rayon::prelude::*;
        let capacity = CACHE_ENTRIES.max(cameras.len());
        let missing: Vec<Camera> = {
            let e = self.entries.lock();
            let mut m: Vec<Camera> = Vec::new();
            for c in cameras {
                if !e.iter().any(|(k, _)| k == c) && !m.contains(c) { m.push(*c); }
            }
            m
        };
        let rendered: Vec<(Camera, Arc<DepthMap>)> = missing.par_iter().map(|c| (*c, Arc::new(DepthMap::render(mesh, c)))).collect();
        let mut e = self.entries.lock();
        e.extend(rendered);
        // Most recently requested last, in request order.
        for c in cameras {
            if let Some(pos) = e.iter().rposition(|(k, _)| k == c) {
                let entry = e.remove(pos);
                e.push(entry);
            }
        }
        while e.len() > capacity {
            e.remove(0);
        }
        cameras.iter().map(|c| e.iter().rfind(|(k, _)| k == c).map(|(_, m)| m.clone()).expect("rendered above")).collect()
    }

    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drop all maps (the mesh changed).
    pub fn clear(&self) {
        self.entries.lock().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use subcraft_mesh::primitives;

    #[test]
    fn cube_depth_and_visibility() {
        let mesh = primitives::cube(2.0);
        let cam = Camera::perspective(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [128, 128]);
        let map = DepthMap::render(&mesh, &cam);
        let center = map.depth[(64 * 128 + 64) as usize];
        assert!((center - 4.0).abs() < 1e-3, "front face at depth 4, got {center}");
        assert!(map.depth[0].is_infinite());
        assert!(map.visible(&cam, Vec3::new(0.2, 0.1, 1.0), Vec3::Z));
        assert!(!map.visible(&cam, Vec3::new(0.2, 0.1, -1.0), -Vec3::Z), "back face hidden");
    }

    #[test]
    fn oblique_thin_layers_are_occluded_in_perspective_and_orthographic_views() {
        let mesh = primitives::thin_slab(1.0, 1.0, 0.002);
        for cam in [
            Camera::perspective(Vec3::new(2.0, 0.35, 1.2), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 100.0, [512, 512]),
            Camera::orthographic(Vec3::new(2.0, 0.35, 1.2), Vec3::ZERO, Vec3::Y, 0.8, 0.1, 100.0, [512, 512]),
        ] {
            let map = DepthMap::render(&mesh, &cam);
            assert!(map.visible(&cam, Vec3::new(0.0, 0.0, 0.001), Vec3::Z), "front surface visible");
            assert!(!map.visible(&cam, Vec3::new(0.0, 0.0, -0.001), Vec3::Z), "same-facing hidden layer occluded");
            assert!(!map.visible(&cam, Vec3::new(0.0, 0.0, -0.001), -Vec3::Z), "back surface occluded");
        }
    }

    #[test]
    fn cache_reuses_until_camera_changes() {
        let mesh = primitives::cube(2.0);
        let cache = DepthCache::new();
        let a = Camera::perspective(Vec3::new(0.0, 0.0, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [64, 64]);
        let m1 = cache.get(&mesh, &a);
        assert!(Arc::ptr_eq(&m1, &cache.get(&mesh, &a)));
        let b = Camera { viewport: [64, 32], ..a };
        assert!(!Arc::ptr_eq(&m1, &cache.get(&mesh, &b)));
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn get_all_keeps_every_radial_copy_cached_and_shrinks_back() {
        let mesh = primitives::cube(2.0);
        let cache = DepthCache::new();
        let view = Camera::perspective(Vec3::new(0.0, 0.5, 5.0), Vec3::ZERO, Vec3::Y, 40.0, 0.1, 50.0, [48, 48]);
        let cams: Vec<Camera> = (0..12).map(|k| view.rotated(Vec3::Y, Vec3::ZERO, k as f32 * 0.5)).collect();
        let first = cache.get_all(&mesh, &cams);
        assert_eq!(cache.len(), 12, "all copies cached, beyond the default size");
        let again = cache.get_all(&mesh, &cams);
        assert!(first.iter().zip(&again).all(|(a, b)| Arc::ptr_eq(a, b)), "second dab reuses every map");
        for (c, m) in cams.iter().zip(&first) {
            assert_eq!(m.depth, DepthMap::render(&mesh, c).depth, "parallel render matches the serial one");
        }
        let view_map = cache.get_all(&mesh, &cams[..1]);
        assert!(Arc::ptr_eq(&view_map[0], &first[0]));
        assert_eq!(cache.len(), CACHE_ENTRIES);
    }
}
