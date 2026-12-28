//! V2 surface geometry in physical pixels. Win32 uses it for pointer hits,
//! Composition for subpixel coverage. Shadows never change the client bounds.
use super::{frame_region, saturation::Brushes, square_part};
use crate::{App, Metrics, Palette, ReminderSheet};
use slint::{Color, ComponentHandle, PhysicalSize};
use windows::{
    UI::{Color as Tint, Composition::*},
    core::Result,
};
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy, PartialEq)]
struct Plate {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    radius: f32,
    tab: bool,
    fill: Color,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Frame {
    body: Plate,
    pin: Option<Plate>,
    scale: f32,
    line: Color,
    line_width: f32,
    contact: Color,
    depth: Color,
    pin_shadow: Color,
    dark: bool,
}

impl Frame {
    fn new(
        size: PhysicalSize,
        scale: f32,
        radius: f32,
        metrics: &Metrics,
        palette: &Palette,
    ) -> Self {
        Self {
            body: Plate {
                x: 0,
                y: 0,
                w: size.width as i32,
                h: size.height as i32,
                radius: radius * scale,
                tab: false,
                fill: palette.get_frost_fill(),
            },
            pin: None,
            scale,
            line: palette.get_frost_line(),
            line_width: metrics.get_frame_width() * scale,
            contact: palette.get_frost_contact(),
            depth: palette.get_frost_depth(),
            pin_shadow: palette.get_frost_pin_shadow(),
            dark: palette.get_dark(),
        }
    }

    pub(super) fn sheet(sheet: &ReminderSheet) -> Self {
        let metrics = sheet.global::<Metrics>();
        let window = sheet.window();
        Self::new(
            window.size(),
            window.scale_factor(),
            metrics.get_sheet_radius(),
            &metrics,
            &sheet.global::<Palette>(),
        )
    }

    pub(super) fn launcher(ui: &App, size: PhysicalSize) -> Self {
        let scale = ui.window().scale_factor();
        let metrics = ui.global::<Metrics>();
        let palette = ui.global::<Palette>();
        let mut frame = Self::new(size, scale, metrics.get_radius(), &metrics, &palette);
        let px = |x: f32| (x * scale).round() as i32;
        let top = px(ui.get_pin_space());
        if top > 0 && top < frame.body.h {
            let left = px(ui.get_pin_x());
            let tab = ui.get_pin_tab();
            let fill = if tab {
                frame.pin_shadow = palette.get_frost_tab_shadow();
                palette.get_panel().with_alpha(0.76)
            } else {
                palette.get_frost_pin()
            };
            frame.pin = Some(Plate {
                x: left,
                y: 0,
                w: px(ui.get_pin_x() + ui.get_pin_width()) - left,
                h: px(metrics.get_pin_height()),
                radius: ui.get_pin_radius() * scale,
                tab,
                fill,
            });
            frame.body.y = top;
            frame.body.h -= top;
        }
        frame
    }

    pub(super) fn pad(self) -> i32 {
        (24. * self.scale).round() as i32
    }

    pub(super) fn region(self) -> HRGN {
        let base = frame_region(self.body.w, self.body.h, self.body.radius);
        let Some(pin) = self.pin else { return base };
        if base.is_null() {
            return base;
        }
        // SAFETY: both regions are private until the caller transfers the
        // combined region to Windows. The temporary is always released.
        unsafe {
            let tab = frame_region(pin.w, pin.h, pin.radius);
            let ready = !tab.is_null()
                && (!pin.tab || square_part(tab, [0, pin.h / 2, pin.w, pin.h]))
                && OffsetRgn(tab, pin.x, pin.y) != RGN_ERROR
                && OffsetRgn(base, 0, self.body.y) != RGN_ERROR
                && CombineRgn(base, base, tab, RGN_OR) != RGN_ERROR;
            if !tab.is_null() {
                DeleteObject(tab);
            }
            if ready {
                base
            } else {
                DeleteObject(base);
                std::ptr::null_mut()
            }
        }
    }
}

fn tint(color: Color) -> Tint {
    Tint {
        A: color.alpha(),
        R: color.red(),
        G: color.green(),
        B: color.blue(),
    }
}

// Integrate the covered horizontal span over a physical pixel.
fn coverage_at(x: i32, y: i32, r: f32) -> u8 {
    let mut amount = 0.;
    for i in 0..16 {
        let dy = (r - y as f32 - (i as f32 + 0.5) / 16.).max(0.);
        let inset = r - (r * r - dy * dy).max(0.).sqrt();
        amount += (x as f32 + 1. - inset).clamp(0., 1.);
    }
    (amount * 255. / 16.).round() as u8
}

#[test]
fn coverage_has_soft_monotone_edges() {
    for r in [11., 15., 18.75, 22.5] {
        let row: Vec<_> = (0..=r as i32 + 1).map(|x| coverage_at(x, 0, r)).collect();
        assert!(row.windows(2).all(|v| v[0] <= v[1]));
        assert!(row.iter().any(|&a| a > 0 && a < 255));
        assert_eq!(row.last(), Some(&255));
    }
}

// One cached alpha mask defines the whole plate, including the area outside
// its arc. The background, tint and shadows all use the same physical pixels.
struct Surface {
    rim: CompositionRoundedRectangleGeometry,
    mask_source: ContainerVisual,
    middle: SpriteVisual,
    ends: f32,
    mask: CompositionVisualSurface,
    coating: SpriteVisual,
    overlay: CompositionVisualSurface,
    plate: ContainerVisual,
    clip: RectangleClip,
}

impl Surface {
    fn draw(
        comp: &Compositor,
        brush: &CompositionBrush,
        frame: Frame,
        plate: Plate,
        root: &ContainerVisual,
    ) -> Result<Self> {
        let group = comp.CreateContainerVisual()?;
        let mut pos = group.Offset()?;
        pos.X = (frame.pad() + plate.x) as f32;
        pos.Y = (frame.pad() + plate.y) as f32;
        group.SetOffset(pos)?;
        let mut size = group.Size()?;
        size.X = plate.w as f32;
        size.Y = plate.h as f32;
        group.SetSize(size)?;
        let mut full = group.RelativeSizeAdjustment()?;
        full.X = 1.;
        full.Y = 1.;
        let rim = comp.CreateRoundedRectangleGeometry()?;
        let mut radius = size;
        radius.X = plate.radius;
        radius.Y = plate.radius;
        let inset = frame.line_width * 0.5;
        let mut inner = radius;
        inner.X -= inset;
        inner.Y -= inset;
        rim.SetCornerRadius(inner)?;
        let mut origin = size;
        origin.X = inset;
        origin.Y = inset;
        rim.SetOffset(origin)?;
        // The lower two corners of a docked tab extend beyond its texture.
        let mut outline = size;
        if plate.tab {
            outline.Y += plate.radius;
        }
        let mut stroke_size = outline;
        stroke_size.X -= frame.line_width;
        stroke_size.Y -= frame.line_width;
        rim.SetSize(stroke_size)?;
        // Rasterise the analytic arc once, rather than a polygonal path on
        // every partial redraw. Transparent pixels remain zero in the mask.
        let bottom = if plate.tab {
            Default::default()
        } else {
            radius
        };
        let clip = comp.CreateRectangleClipWithSidesAndRadius(
            0., 0., size.X, size.Y, radius, radius, bottom, bottom,
        )?;
        // Some Windows drivers rasterize RectangleClip and ShapeVisual with
        // binary coverage, even on a scaled VisualSurface. Cache the coverage
        // of each boundary row explicitly, sharing it with its reflection.
        let mask_source = comp.CreateContainerVisual()?;
        mask_source.SetSize(size)?;
        let rows = plate.radius.ceil() as i32;
        let white = |alpha| Tint {
            A: alpha,
            R: 255,
            G: 255,
            B: 255,
        };
        let ends = if plate.tab { rows } else { rows * 2 } as f32;
        let middle = comp.CreateSpriteVisual()?;
        let mut body = size;
        body.Y -= ends;
        middle.SetSize(body)?;
        let mut offset = middle.Offset()?;
        offset.Y = rows as f32;
        middle.SetOffset(offset)?;
        middle.SetBrush(&comp.CreateColorBrushWithColor(white(255))?)?;
        mask_source.Children()?.InsertAtTop(&middle)?;
        for y in 0..rows {
            let row = comp.CreateLinearGradientBrush()?;
            let mut end = row.EndPoint()?;
            end.X = 1.;
            end.Y = 0.;
            row.SetEndPoint(end)?;
            let stops = row.ColorStops()?;
            let edge: Vec<_> = (0..=rows)
                .map(|x| coverage_at(x, y, plate.radius))
                .collect();
            for x in 0..plate.w.min(rows + 1) {
                let a = edge[x as usize];
                if x > 0 && x < rows && a == edge[x as usize - 1] && a == edge[x as usize + 1] {
                    continue;
                }
                let t = (x as f32 + 0.5) / size.X;
                stops.Append(&comp.CreateColorGradientStopWithOffsetAndColor(t, white(a))?)?;
            }
            for x in (0..=rows).rev() {
                let a = edge[x as usize];
                if x > 0 && x < rows && a == edge[x as usize - 1] && a == edge[x as usize + 1] {
                    continue;
                }
                let t = 1. - (x as f32 + 0.5) / size.X;
                stops.Append(&comp.CreateColorGradientStopWithOffsetAndColor(t, white(a))?)?;
            }
            for bottom_row in [false, true] {
                if bottom_row && plate.tab {
                    break;
                }
                let strip = comp.CreateSpriteVisual()?;
                let mut line = size;
                line.Y = 1.;
                strip.SetSize(line)?;
                if bottom_row {
                    let mut anchor = strip.RelativeOffsetAdjustment()?;
                    anchor.Y = 1.;
                    strip.SetRelativeOffsetAdjustment(anchor)?;
                }
                offset.Y = if bottom_row {
                    -(y + 1) as f32
                } else {
                    y as f32
                };
                strip.SetOffset(offset)?;
                strip.SetBrush(&row)?;
                mask_source.Children()?.InsertAtTop(&strip)?;
            }
        }
        let mask = comp.CreateVisualSurface()?;
        mask.SetSourceVisual(&mask_source)?;
        mask.SetSourceSize(size)?;
        let coverage = comp.CreateSurfaceBrushWithSurface(&mask)?;

        // The shadow receives alpha only. No opaque copy of the panel behind
        // the glass can show through an antialiased pixel on a partial redraw.
        let shadow = |color, dy: f32, blur: f32| -> Result<()> {
            let halo = comp.CreateDropShadow()?;
            halo.SetMask(&coverage)?;
            halo.SetColor(tint(color))?;
            let mut offset = halo.Offset()?;
            offset.Y = dy * frame.scale;
            halo.SetOffset(offset)?;
            halo.SetBlurRadius(blur * 1.5 * frame.scale)?;
            let layer = comp.CreateSpriteVisual()?;
            layer.SetRelativeSizeAdjustment(full)?;
            layer.SetShadow(&halo)?;
            group.Children()?.InsertAtTop(&layer)
        };
        if frame.pin == Some(plate) {
            let (y, blur) = if plate.tab { (-2., 8.) } else { (3., 9.) };
            shadow(frame.pin_shadow, y, blur)?;
        } else {
            shadow(frame.depth, 5., if frame.dark { 14. } else { 13. })?;
            shadow(frame.contact, 1., if frame.dark { 2. } else { 3. })?;
        }

        let backdrop = comp.CreateMaskBrush()?;
        let glass = comp.CreateSpriteVisual()?;
        glass.SetRelativeSizeAdjustment(full)?;
        if backdrop.SetSource(brush).is_ok() {
            backdrop.SetMask(&coverage)?;
            glass.SetBrush(&backdrop)?;
        } else {
            // A raw HostBackdropBrush (pin, or the saturation fallback) can be
            // drawn directly even when Windows rejects it as a mask source.
            glass.SetBrush(brush)?;
            glass.SetClip(&clip)?;
        }
        group.Children()?.InsertAtTop(&glass)?;

        let stroke = comp.CreateSpriteShapeWithGeometry(&rim)?;
        stroke.SetStrokeThickness(frame.line_width)?;
        stroke.SetStrokeBrush(&comp.CreateColorBrushWithColor(tint(frame.line))?)?;
        let coating = comp.CreateSpriteVisual()?;
        coating.SetSize(size)?;
        coating.SetBrush(&comp.CreateColorBrushWithColor(tint(plate.fill))?)?;
        let line = comp.CreateShapeVisual()?;
        line.SetRelativeSizeAdjustment(full)?;
        line.Shapes()?.Append(&stroke)?;
        coating.Children()?.InsertAtTop(&line)?;
        let overlay = comp.CreateVisualSurface()?;
        overlay.SetSourceVisual(&coating)?;
        overlay.SetSourceSize(size)?;
        let paint = comp.CreateMaskBrush()?;
        paint.SetSource(&comp.CreateSurfaceBrushWithSurface(&overlay)?)?;
        paint.SetMask(&coverage)?;
        let face = comp.CreateSpriteVisual()?;
        face.SetBrush(&paint)?;
        face.SetRelativeSizeAdjustment(full)?;
        group.Children()?.InsertAtTop(&face)?;
        root.Children()?.InsertAtTop(&group)?;
        Ok(Self {
            rim,
            mask_source,
            middle,
            ends,
            mask,
            overlay,
            coating,
            plate: group,
            clip,
        })
    }
}

pub(super) struct Scene {
    frame: Frame,
    body: Surface,
}

impl Scene {
    pub(super) fn draw(
        comp: &Compositor,
        brushes: &Brushes,
        target: &Desktop::DesktopWindowTarget,
        frame: Frame,
    ) -> Result<Self> {
        let root = comp.CreateContainerVisual()?;
        let mut full = root.RelativeSizeAdjustment()?;
        full.X = 1.;
        full.Y = 1.;
        root.SetRelativeSizeAdjustment(full)?;
        if let Some(pin) = frame.pin {
            Surface::draw(comp, &brushes.desktop, frame, pin, &root)?;
        }
        let body = Surface::draw(comp, &brushes.panel, frame, frame.body, &root)?;
        target.SetRoot(&root)?;
        Ok(Self { frame, body })
    }

    // During height animations keep all brushes, visuals and shadows live.
    pub(super) fn fit(&mut self, frame: Frame) -> Result<bool> {
        if self.frame == frame {
            return Ok(true);
        }
        let mut resized = self.frame;
        resized.body.h = frame.body.h;
        if resized != frame {
            return Ok(false);
        }
        let mut size = self.body.plate.Size()?;
        size.Y = frame.body.h as f32;
        let mut inner = size;
        inner.X -= frame.line_width;
        inner.Y -= frame.line_width;
        self.body.rim.SetSize(inner)?;
        self.body.coating.SetSize(size)?;
        self.body.overlay.SetSourceSize(size)?;
        let mut body = size;
        body.Y -= self.body.ends;
        self.body.middle.SetSize(body)?;
        self.body.mask_source.SetSize(size)?;
        self.body.mask.SetSourceSize(size)?;
        self.body.plate.SetSize(size)?;
        self.body.clip.SetBottom(size.Y)?;
        self.frame = frame;
        Ok(true)
    }
}
