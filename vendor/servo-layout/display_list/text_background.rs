/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Painting for `background-clip: text`.
//!
//! WebRender cannot use text as a clip. The glyphs are drawn in narrow cells instead, each in
//! the color the background has at the middle of the cell. No offscreen surface is needed.

use std::rc::Rc;
use std::sync::Arc;

use app_units::Au;
use style::computed_values::background_clip::single_value::T as Clip;
use style::properties::ComputedValues;
use webrender_api::units::{LayoutPoint, LayoutRect, LayoutSize};
use webrender_api::{ColorF, CommonItemProperties, GlyphInstance};

use super::background::{self, BackgroundPainter, TileLayout, get_cyclic};
use super::gradient::{self, GradientLine, ResolvedGradient};
use super::{BuilderForBoxFragment, DisplayListBuilder, rgba};
use crate::context::ResolvedImage;
use crate::fragment_tree::BoxFragment;
use crate::geom::PhysicalPoint;
use crate::replaced::NaturalSizes;

/// A box whose background is only visible through the text inside it.
pub(crate) struct TextBackground {
    pub fragment: Arc<BoxFragment>,
    /// The origin of the containing block of the box.
    pub origin: PhysicalPoint<Au>,
    /// An outer box with such a background.
    pub parent: Option<Rc<TextBackground>>,
}

impl std::fmt::Debug for TextBackground {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "TextBackground at {:?}", self.origin)
    }
}

pub(crate) fn has_text_background(style: &ComputedValues) -> bool {
    style.get_background().background_clip.0.contains(&Clip::Text)
}

enum Paint {
    Color(ColorF),
    Gradient(TileLayout, ResolvedGradient),
}

/// The largest number of cells one text fragment is divided into.
const MAX_CELLS: f32 = 400.;

impl TextBackground {
    /// The layers of the box that are clipped to text, from bottom to top.
    fn layers(&self, builder: &mut DisplayListBuilder) -> (LayoutRect, Vec<Paint>) {
        let fragment = self.fragment.with_style();
        let box_builder = BuilderForBoxFragment::new(&fragment, self.origin);
        let style: &ComputedValues = fragment.style();
        let painter = BackgroundPainter {
            style,
            positioning_area_override: None,
            painting_area_override: None,
        };
        let background = style.get_background();
        let is_text = |index| *get_cyclic(&background.background_clip.0, index) == Clip::Text;
        let mut layers = Vec::new();

        let color = style.resolve_color(&background.background_color);
        if color.alpha > 0. && is_text(background.background_image.0.len() - 1) {
            layers.push(Paint::Color(rgba(color)));
        }

        let node = fragment.base.tag.map(|tag| tag.node);
        for (index, image) in background.background_image.0.iter().enumerate().rev() {
            if !is_text(index) {
                continue;
            }
            match builder.image_resolver.resolve_image(node, image) {
                Ok(ResolvedImage::Gradient(gradient)) => {
                    let painting_area = painter.painting_area(&box_builder, builder, index);
                    let positioning_area = painter.positioning_area(&box_builder, builder, index);
                    let Some(tiles) = background::layout_tiles(
                        positioning_area,
                        painting_area,
                        get_cyclic(&background.background_size.0, index),
                        get_cyclic(&background.background_repeat.0, index),
                        get_cyclic(&background.background_position_x.0, index),
                        get_cyclic(&background.background_position_y.0, index),
                        NaturalSizes::empty(),
                    ) else {
                        continue;
                    };
                    let gradient = gradient::resolve(style, gradient, tiles.tile_size);
                    layers.push(Paint::Gradient(tiles, gradient));
                },
                Ok(ResolvedImage::Color(color)) => {
                    layers.push(Paint::Color(rgba(style.resolve_color(color))));
                },
                // The colors of a picture are not known here. Readable text matters more.
                Ok(ResolvedImage::Image { .. }) if layers.is_empty() => {
                    layers.push(Paint::Color(ColorF::BLACK));
                },
                _ => {},
            }
        }
        (box_builder.border_rect, layers)
    }

    /// Draw the glyphs, which are in `builder.glyph_buffer`, in the colors of the background.
    pub(super) fn paint(
        &self,
        builder: &mut DisplayListBuilder,
        common: &CommonItemProperties,
        glyph_bounds: LayoutRect,
        font_key: webrender_api::FontInstanceKey,
        glyph_reach: f32,
    ) {
        if let Some(parent) = &self.parent {
            parent.paint(builder, common, glyph_bounds, font_key, glyph_reach);
        }
        let (area, layers) = self.layers(builder);
        let Some(area) = area.intersection(&glyph_bounds) else {
            return;
        };
        if layers.is_empty() {
            return;
        }

        let (columns, rows) = cell_counts(area.size(), &layers);
        let step = LayoutSize::new(area.width() / columns as f32, area.height() / rows as f32);
        for row in 0..rows {
            let top = area.min.y + row as f32 * step.height;
            let mut left = area.min.x;
            let mut color = color_at(
                &layers,
                LayoutPoint::new(left + step.width / 2., top + step.height / 2.),
            );
            for column in 1..=columns {
                let edge = area.min.x + column as f32 * step.width;
                let next = (column < columns).then(|| {
                    color_at(
                        &layers,
                        LayoutPoint::new(edge + step.width / 2., top + step.height / 2.),
                    )
                });
                // Neighbors in the same color form one cell.
                if next.is_some_and(|next| nearly_equal(next, color)) {
                    continue;
                }
                let cell = LayoutRect::new(
                    LayoutPoint::new(left, top),
                    LayoutPoint::new(edge, top + step.height),
                );
                push_cell(builder, common, glyph_bounds, font_key, glyph_reach, cell, color);
                left = edge;
                color = next.unwrap_or(color);
            }
        }
    }
}

fn push_cell(
    builder: &mut DisplayListBuilder,
    common: &CommonItemProperties,
    glyph_bounds: LayoutRect,
    font_key: webrender_api::FontInstanceKey,
    glyph_reach: f32,
    cell: LayoutRect,
    color: ColorF,
) {
    let Some(clip_rect) = common.clip_rect.intersection(&cell) else {
        return;
    };
    if color.a <= 0. {
        return;
    }
    let near = LayoutRect::new(cell.min, cell.max).inflate(glyph_reach, glyph_reach);
    let glyphs: Vec<GlyphInstance> = builder
        .glyph_buffer
        .iter()
        .filter(|glyph| near.contains(glyph.point))
        .copied()
        .collect();
    if glyphs.is_empty() {
        return;
    }
    let common = CommonItemProperties {
        clip_rect,
        ..*common
    };
    builder.webrender_display_list_builder.push_text(
        &common,
        glyph_bounds,
        &glyphs,
        font_key,
        color,
        None,
    );
}

fn cell_counts(area: LayoutSize, layers: &[Paint]) -> (usize, usize) {
    let (mut varies_x, mut varies_y) = (false, false);
    for layer in layers {
        let Paint::Gradient(tiles, gradient) = layer else {
            continue;
        };
        match gradient.line {
            GradientLine::Linear(start, end) => {
                varies_x |= (start.x - end.x).abs() > 0.01;
                varies_y |= (start.y - end.y).abs() > 0.01;
            },
            _ => (varies_x, varies_y) = (true, true),
        }
        // Tiles, or a tile that does not cover the text, change along both axes.
        varies_x |= tiles.tile_size.width < area.width;
        varies_y |= tiles.tile_size.height < area.height;
    }
    let (along_x, along_y): (f32, f32) = match (varies_x, varies_y) {
        (true, true) => {
            let size = (area.width * area.height / MAX_CELLS).sqrt().max(3.);
            (area.width / size, area.height / size)
        },
        (true, false) => (area.width / 3., 1.),
        (false, true) => (1., area.height / 2.),
        (false, false) => (1., 1.),
    };
    let count = |cells: f32| cells.ceil().clamp(1., MAX_CELLS) as usize;
    (count(along_x), count(along_y))
}

fn nearly_equal(a: ColorF, b: ColorF) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() < 1. / 512.;
    near(a.r, b.r) && near(a.g, b.g) && near(a.b, b.b) && near(a.a, b.a)
}

fn color_at(layers: &[Paint], point: LayoutPoint) -> ColorF {
    let mut result = ColorF::TRANSPARENT.premultiplied();
    for layer in layers {
        let color = match layer {
            Paint::Color(color) => *color,
            Paint::Gradient(tiles, gradient) => {
                if !tiles.bounds.contains(point) {
                    continue;
                }
                let mut offset = point - tiles.bounds.min;
                let period = tiles.tile_size + tiles.tile_spacing;
                if tiles.repeat {
                    offset.x = offset.x.rem_euclid(period.width);
                    offset.y = offset.y.rem_euclid(period.height);
                }
                if offset.x > tiles.tile_size.width || offset.y > tiles.tile_size.height {
                    continue;
                }
                gradient.color_at(offset.to_point())
            },
        }
        .premultiplied();
        let rest = 1. - color.a;
        result.r = color.r + result.r * rest;
        result.g = color.g + result.g * rest;
        result.b = color.b + result.b * rest;
        result.a = color.a + result.a * rest;
    }
    if result.a <= 0. {
        return ColorF::TRANSPARENT;
    }
    ColorF::new(
        result.r / result.a,
        result.g / result.a,
        result.b / result.a,
        result.a,
    )
}
