use super::*;

/// Read the raw VTEX index stored in a cell's texture_indices array.
pub fn raw_vtex_index_at_patch(cell: &TerrainCell<'_>, patch_x: usize, patch_y: usize) -> u16 {
    let parent_index = (patch_x / 4) + 4 * (patch_y / 4);
    let shape_index = (patch_x % 4) + 4 * (patch_y % 4);
    cell.texture_indices[parent_index][shape_index]
}

/// Resolve a raw VTEX index to a texture path string.
pub fn resolve_raw_vtex<'a>(cell: &TerrainCell<'a>, raw_vtex_index: u16, default: &'a str) -> &'a str {
    if raw_vtex_index == 0 {
        return default;
    }
    cell.texture_table.get(&(raw_vtex_index - 1)).copied().unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_default_cell() -> TerrainCell<'static> {
        TerrainCell {
            grid: (0, 0),
            heights: Box::new([[0.0; 65]; 65]),
            normals: TerrainNormals::Encoded(Box::new([[[0, 0, 1]; 65]; 65])),
            colors: TerrainColors::Encoded(Box::new([[[255; 3]; 65]; 65])),
            texture_indices: Box::new([[0; 16]; 16]),
            texture_table: Arc::new(IndexMap::default()),
        }
    }

    #[test]
    fn default_cell_is_detected_as_default() {
        assert!(make_default_cell().is_default());
    }

    #[test]
    fn cell_with_nonuniform_heights_is_not_default() {
        let mut cell = make_default_cell();
        cell.heights[0][1] = 1.0;

        assert!(!cell.is_default());
    }

    #[test]
    fn cell_with_custom_normals_is_not_default() {
        let mut cell = make_default_cell();
        let TerrainNormals::Encoded(normals) = &mut cell.normals else {
            unreachable!();
        };
        normals.as_flattened_mut()[1] = [1, 0, 0];

        assert!(!cell.is_default());
    }

    #[test]
    fn cell_with_custom_colors_is_not_default() {
        let mut cell = make_default_cell();
        let TerrainColors::Encoded(colors) = &mut cell.colors else {
            unreachable!();
        };
        colors.as_flattened_mut()[2] = [128, 255, 255];

        assert!(!cell.is_default());
    }

    #[test]
    fn cell_with_vtex_assignment_is_not_default() {
        let mut cell = make_default_cell();
        cell.texture_indices[0][0] = 1;

        assert!(!cell.is_default());
    }
}
