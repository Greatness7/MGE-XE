//! Groups landscape cells into rectangular regions.

use hashbrown::HashSet;

/// One rectangle of landscape cells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerrainRegion {
    /// Minimum covered cell X coordinate.
    pub min_x: i32,
    /// Maximum covered cell X coordinate.
    pub max_x: i32,
    /// Minimum covered cell Y coordinate.
    pub min_y: i32,
    /// Maximum covered cell Y coordinate.
    pub max_y: i32,
}

impl TerrainRegion {
    /// Returns the region width in cells.
    pub fn width(&self) -> i32 {
        self.max_x - self.min_x + 1
    }

    /// Returns the region height in cells.
    pub fn height(&self) -> i32 {
        self.max_y - self.min_y + 1
    }
}

/// Rectangular regions that together cover every landscape cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerrainRegions {
    /// Regions in the order they were grown, scanning rows from the minimum cell.
    pub regions: Vec<TerrainRegion>,
}

/// Groups landscape cell coordinates into rectangular regions.
///
/// Starting from the top-left unvisited cell, each seed expands outward (up, down, left, right)
/// in a loop until no further neighbours are found, greedily absorbing adjacent cells into one
/// rectangular bounding box.
pub fn build_terrain_regions<I>(land_keys: I) -> TerrainRegions
where
    I: IntoIterator<Item = (i32, i32)>,
{
    let keys: Vec<(i32, i32)> = land_keys.into_iter().collect();
    if keys.is_empty() {
        return TerrainRegions::default();
    }

    let mut unvisited: HashSet<(i32, i32)> = keys.iter().copied().collect();

    let mut map_min_x = i32::MAX;
    let mut map_max_x = i32::MIN;
    let mut map_min_y = i32::MAX;
    let mut map_max_y = i32::MIN;

    for &(x, y) in &keys {
        map_min_x = map_min_x.min(x);
        map_max_x = map_max_x.max(x);
        map_min_y = map_min_y.min(y);
        map_max_y = map_max_y.max(y);
    }

    let mut regions = Vec::new();

    for y in map_min_y..=map_max_y {
        for x in map_min_x..=map_max_x {
            if !unvisited.contains(&(x, y)) {
                continue;
            }

            unvisited.remove(&(x, y));

            let mut r_min_x = x;
            let mut r_max_x = x;
            let mut r_min_y = y;
            let mut r_max_y = y;

            // Extend on each axis separately so the region bounding box stays rectangular.
            // Cells on the orthogonal edges of the current rectangle are also considered,
            // which gives the greedily-absorbed "one cell thick border" expansion semantics.
            let mut continue_search = true;
            while continue_search {
                continue_search = false;

                let mut extend = false;
                for search_x in (r_min_x - 1)..=(r_max_x + 1) {
                    if unvisited.contains(&(search_x, r_min_y - 1)) {
                        unvisited.remove(&(search_x, r_min_y - 1));
                        extend = true;
                    }
                }
                if extend {
                    r_min_y -= 1;
                    continue_search = true;
                }

                let mut extend = false;
                for search_x in (r_min_x - 1)..=(r_max_x + 1) {
                    if unvisited.contains(&(search_x, r_max_y + 1)) {
                        unvisited.remove(&(search_x, r_max_y + 1));
                        extend = true;
                    }
                }
                if extend {
                    r_max_y += 1;
                    continue_search = true;
                }

                let mut extend = false;
                for search_y in (r_min_y - 1)..=(r_max_y + 1) {
                    if unvisited.contains(&(r_min_x - 1, search_y)) {
                        unvisited.remove(&(r_min_x - 1, search_y));
                        extend = true;
                    }
                }
                if extend {
                    r_min_x -= 1;
                    continue_search = true;
                }

                let mut extend = false;
                for search_y in (r_min_y - 1)..=(r_max_y + 1) {
                    if unvisited.contains(&(r_max_x + 1, search_y)) {
                        unvisited.remove(&(r_max_x + 1, search_y));
                        extend = true;
                    }
                }
                if extend {
                    r_max_x += 1;
                    continue_search = true;
                }
            }

            regions.push(TerrainRegion {
                min_x: r_min_x,
                max_x: r_max_x,
                min_y: r_min_y,
                max_y: r_max_y,
            });
        }
    }

    TerrainRegions { regions }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input() {
        let layout = build_terrain_regions(std::iter::empty());
        assert!(layout.regions.is_empty());
    }

    #[test]
    fn single_cell() {
        let layout = build_terrain_regions([(0, 0)]);
        assert_eq!(layout.regions.len(), 1);
        let r = &layout.regions[0];
        assert_eq!(r.width(), 1);
        assert_eq!(r.height(), 1);
    }

    #[test]
    fn two_adjacent_cells() {
        let layout = build_terrain_regions([(0, 0), (1, 0)]);
        assert_eq!(layout.regions.len(), 1, "adjacent cells should merge into one region");
    }

    #[test]
    fn two_disconnected_cells() {
        let layout = build_terrain_regions([(0, 0), (10, 10)]);
        assert_eq!(layout.regions.len(), 2, "disconnected cells should produce two regions");
    }

    #[test]
    fn l_shaped_group() {
        // (0,0),(1,0),(0,1): L-shape
        let layout = build_terrain_regions([(0, 0), (1, 0), (0, 1)]);
        assert_eq!(layout.regions.len(), 1, "connected L-shape should be one region");
        let r = &layout.regions[0];
        assert_eq!(r.min_x, 0);
        assert_eq!(r.max_x, 1);
        assert_eq!(r.min_y, 0);
        assert_eq!(r.max_y, 1);
    }
}
