//! Deletion of Kitty placements. Screen-coordinate selectors use the live
//! screen, not a user's independently scrolled viewport.
use super::{AlacrittyCore, HashSet};
use crate::media::KittyHeader;

impl AlacrittyCore {
    pub(super) fn delete_kitty(&mut self, header: &KittyHeader<'_>) -> Result<(), &'static str> {
        let selector = header.get(b'd').unwrap_or("a");
        let upper = selector
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_uppercase);
        let selector = selector.to_ascii_lowercase();
        let allowed: &[u8] = match selector.as_str() {
            "a" | "c" => b"adq",
            "i" => b"adiqp",
            "p" => b"adqxy",
            "q" => b"adqxyz",
            "x" => b"adqx",
            "y" => b"adqy",
            "z" => b"adqz",
            "r" => b"adqxy",
            _ => return Err("ENOTSUP:unsupported deletion selector"),
        };
        if !header.payload.is_empty()
            || header
                .fields
                .iter()
                .enumerate()
                .any(|(key, value)| value.is_some() && !allowed.contains(&(key as u8)))
        {
            return Err("EINVAL:invalid deletion parameters");
        }
        if selector == "i" {
            let id = header
                .number(b'i')
                .filter(|id| *id != 0)
                .ok_or("EINVAL:missing image identifier")?;
            let placement = match header.get(b'p') {
                Some(_) => Some(
                    header
                        .number(b'p')
                        .filter(|p| *p != 0)
                        .ok_or("EINVAL:invalid placement identifier")?,
                ),
                None => None,
            };
            self.images.remove_kitty(id, placement, upper);
            return Ok(());
        }
        if selector == "r" {
            let start = header.number(b'x').ok_or("EINVAL:missing image range")?;
            let end = header.number(b'y').ok_or("EINVAL:missing image range")?;
            if start > end {
                return Err("EINVAL:invalid image range");
            }
            let ids: Vec<_> = self
                .images
                .kitty_assets
                .keys()
                .copied()
                .filter(|id| (*id >= start) && (*id <= end))
                .collect();
            for id in ids {
                self.images.remove_kitty(id, None, upper);
            }
            return Ok(());
        }
        let coordinate = |key: u8, limit: u16| -> Result<i32, &'static str> {
            let value = header
                .number(key)
                .filter(|n| *n > 0 && *n <= u32::from(limit))
                .ok_or("EINVAL:invalid cell coordinate")?;
            Ok(value as i32 - 1)
        };
        let x = if matches!(selector.as_str(), "p" | "q" | "x") {
            Some(coordinate(b'x', self.size.cols)?)
        } else {
            None
        };
        let y = if matches!(selector.as_str(), "p" | "q" | "y") {
            Some(coordinate(b'y', self.size.rows)?)
        } else {
            None
        };
        let z = if matches!(selector.as_str(), "q" | "z") {
            Some(
                header
                    .get(b'z')
                    .ok_or("EINVAL:missing z-index")?
                    .parse::<i32>()
                    .map_err(|_| "EINVAL:invalid z-index")?,
            )
        } else {
            None
        };
        let cursor = self.terminal.lock().grid().cursor.point;
        let target_x = x.unwrap_or(cursor.column.0 as i32);
        let target_y = y.unwrap_or(cursor.line.0);
        let tokens: HashSet<_> = {
            let term = self.terminal.lock();
            self.images
                .positioned(term.grid(), self.size, 0)
                .into_iter()
                .filter(|(p, col, row)| {
                    if !p.kitty {
                        return false;
                    }
                    let width = p
                        .pixel_width
                        .div_ceil(u32::from(self.size.cell_width_px.max(1)))
                        as i32;
                    let height = p
                        .pixel_height
                        .div_ceil(u32::from(self.size.cell_height_px.max(1)))
                        as i32;
                    let hit_x = *col <= target_x && col.saturating_add(width) > target_x;
                    let hit_y = *row <= target_y && row.saturating_add(height) > target_y;
                    match selector.as_str() {
                        "a" => true,
                        "c" | "p" => hit_x && hit_y,
                        "q" => hit_x && hit_y && Some(p.z_index) == z,
                        "x" => hit_x,
                        "y" => hit_y,
                        "z" => Some(p.z_index) == z,
                        _ => false,
                    }
                })
                .map(|(p, _, _)| p.token)
                .collect()
        };
        let before: HashSet<_> = self
            .images
            .placements
            .iter()
            .filter_map(|p| p.kitty_id)
            .collect();
        self.images
            .placements
            .retain(|p| !tokens.contains(&p.token));
        self.images.prune_orphans();
        self.images.bytes = self
            .images
            .placements
            .iter()
            .map(|p| p.image.bgra.len())
            .sum();
        if upper {
            let remaining: HashSet<_> = self
                .images
                .placements
                .iter()
                .filter_map(|p| p.kitty_id)
                .collect();
            for id in before.difference(&remaining) {
                if let Some(asset) = self.images.kitty_assets.remove(id) {
                    self.images.kitty_asset_bytes = self
                        .images
                        .kitty_asset_bytes
                        .saturating_sub(asset.bgra.len());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerminalGridSize;
    use alacritty_terminal::grid::Scroll;

    fn term() -> AlacrittyCore {
        AlacrittyCore::new(
            TerminalGridSize {
                cols: 10,
                rows: 4,
                cell_width_px: 8,
                cell_height_px: 10,
            },
            20,
        )
        .unwrap()
    }
    fn image(vt: &mut AlacrittyCore, id: u32, row: u32, col: u32, z: i32) {
        let wire = format!(
            "\x1b[{row};{col}H\x1b_Ga=T,i={id},p=1,f=32,s=1,v=1,c=2,r=2,z={z},C=1;/wAA/w==\x1b\\"
        );
        vt.feed(wire.as_bytes());
    }
    fn ids(vt: &AlacrittyCore) -> HashSet<u32> {
        vt.images
            .placements
            .iter()
            .filter_map(|p| p.kitty_id)
            .collect()
    }

    #[test]
    fn default_deletes_only_live_kitty_placements_and_soft_delete_preserves_asset() {
        let mut vt = term();
        image(&mut vt, 1, 1, 1, 0);
        vt.feed(b"\x1bP0;1q#1;2;100;0;0!3@\x1b\\");
        vt.feed(b"\x1b[?1049h");
        image(&mut vt, 2, 1, 1, 0);
        vt.feed(b"\x1b_Ga=d\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([1]));
        assert!(vt.images.kitty_assets.contains_key(&2));
        vt.feed(b"\x1b_Ga=p,i=2,p=1,C=1\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([1, 2]));
        vt.feed(b"\x1b[?1049l");
        vt.feed(b"\x1b_Ga=d,d=A\x1b\\");
        assert!(!ids(&vt).contains(&1));
        assert!(!vt.images.kitty_assets.contains_key(&1));
        assert_eq!(vt.snapshot().images.len(), 1, "SIXEL remains");
    }

    #[test]
    fn coordinate_and_z_deletes_use_cells_and_exact_z() {
        let mut vt = term();
        image(&mut vt, 1, 1, 1, -1);
        image(&mut vt, 2, 1, 1, -2);
        image(&mut vt, 3, 3, 7, 2);
        // A point inside the image, not just its origin; same-layer z values differ.
        vt.feed(b"\x1b_Ga=d,d=q,x=2,y=2,z=-2\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([1, 3]));
        vt.feed(b"\x1b_Ga=d,d=x,x=8\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([1]));
        image(&mut vt, 4, 1, 6, 5);
        image(&mut vt, 5, 3, 6, 5);
        vt.feed(b"\x1b_Ga=d,d=z,z=5\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([1]));
        vt.feed(b"\x1b[2;2H\x1b_Ga=d,d=c\x1b\\");
        assert!(ids(&vt).is_empty());
    }

    #[test]
    fn deletes_use_live_screen_when_viewing_scrollback_and_range_spans_screens() {
        let mut vt = term();
        image(&mut vt, 11, 1, 1, 0);
        vt.feed(b"\r\n1\r\n2\r\n3\r\n4");
        image(&mut vt, 12, 2, 6, 0);
        vt.scroll(Scroll::Top);
        vt.feed(b"\x1b_Ga=d,d=p,x=6,y=2\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([11]));
        vt.feed(b"\x1b[?1049h");
        image(&mut vt, 13, 1, 1, 0);
        vt.feed(b"\x1b_Ga=d,d=R,x=11,y=13\x1b\\");
        assert!(ids(&vt).is_empty());
        assert!(!vt.images.kitty_assets.contains_key(&11));
        assert!(!vt.images.kitty_assets.contains_key(&13));
    }

    #[test]
    fn hard_reset_clears_assets_and_partial_upload_but_not_old_snapshot_pixels() {
        let mut vt = term();
        image(&mut vt, 1, 1, 1, 0);
        let snapshot = vt.snapshot();
        vt.feed(b"\x1b_Ga=t,i=2,f=32,s=1,v=1,m=1;/wAA\x1b\\");
        // Fragment the RIS itself across feed calls.
        vt.feed(b"\x1b");
        vt.feed(b"c");
        assert!(vt.snapshot().images.is_empty());
        assert!(vt.images.kitty_assets.is_empty());
        assert_eq!(vt.images.kitty_asset_bytes, 0);
        assert_eq!(&snapshot.images[0].pixels.bgra[..4], &[0, 0, 255, 255]);
        let reply = vt.feed(b"\x1b_Ga=p,i=1,C=1\x1b\\");
        assert!(String::from_utf8_lossy(&reply.pty_replies).contains("ENOENT"));
        vt.feed(b"\x1b_Gm=0;/w==\x1b\\");
        assert!(!vt.images.kitty_assets.contains_key(&2));
    }

    #[test]
    fn uppercase_id_delete_releases_orphaned_descendant_images() {
        let mut vt = term();
        image(&mut vt, 1, 1, 1, 0);
        vt.feed(b"\x1b_Ga=t,i=2,f=32,s=1,v=1;AP8A/w==\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=2,p=2,P=1,Q=1,H=1\x1b\\");
        vt.feed(b"\x1b_Ga=d,d=I,i=1\x1b\\");
        assert!(vt.images.placements.is_empty());
        assert!(!vt.images.kitty_assets.contains_key(&1));
        assert!(!vt.images.kitty_assets.contains_key(&2));
        assert_eq!(vt.images.kitty_asset_bytes, 0);
    }

    #[test]
    fn invalid_selectors_do_not_change_placements_and_parent_deletion_cascades() {
        let mut vt = term();
        image(&mut vt, 1, 1, 1, 0);
        vt.feed(b"\x1b_Ga=t,i=2,f=32,s=1,v=1;AP8A/w==\x1b\\");
        vt.feed(b"\x1b_Ga=p,i=2,p=2,P=1,Q=1,H=5,V=2\x1b\\");
        vt.feed(b"\x1b_Ga=d,d=p,x=0,y=1\x1b\\");
        vt.feed(b"\x1b_Ga=d,d=r,x=5,y=1\x1b\\");
        assert_eq!(ids(&vt), HashSet::from([1, 2]));
        vt.feed(b"\x1b_Ga=d,d=p,x=1,y=1\x1b\\");
        assert!(ids(&vt).is_empty());
    }
}
