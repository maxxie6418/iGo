//! Optional V2 colour boost on the sampled desktop, before the V2 surface tint and Slint foreground.
use windows::{
    Foundation::{IPropertyValue, PropertyValue},
    Graphics::Effects::{
        IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
    },
    UI::Composition::{CompositionBrush, CompositionEffectSourceParameter, Compositor},
    Win32::{
        Foundation::{E_BOUNDS, E_INVALIDARG, E_NOTIMPL},
        Graphics::Direct2D::{CLSID_D2D1Saturation, D2D1_SATURATION_PROP_SATURATION},
        System::WinRT::Graphics::Direct2D::{
            GRAPHICS_EFFECT_PROPERTY_MAPPING, IGraphicsEffectD2D1Interop,
            IGraphicsEffectD2D1Interop_Impl,
        },
    },
    core::{GUID, HSTRING, Interface, PCWSTR, Result, implement},
};

const SATURATION: f32 = 1.45;

// V2 applies saturation to the launcher, but only blur to the pin.
pub(super) struct Brushes {
    pub(super) desktop: CompositionBrush,
    pub(super) panel: CompositionBrush,
}

impl Brushes {
    pub(super) fn new(comp: &Compositor) -> Result<Self> {
        let desktop: CompositionBrush = comp.CreateHostBackdropBrush()?.cast()?;
        let panel = enhanced(comp, &desktop).unwrap_or_else(|_| desktop.clone());
        Ok(Self { desktop, panel })
    }
}

fn enhanced(comp: &Compositor, desktop: &CompositionBrush) -> Result<CompositionBrush> {
    let input = HSTRING::from("Desktop");
    let effect: IGraphicsEffect = Saturation {
        source: CompositionEffectSourceParameter::Create(&input)?,
    }
    .into();
    let factory = comp.CreateEffectFactory(&effect)?;
    let brush = factory.CreateBrush()?;
    factory.ExtendedError()?.ok()?;
    brush.SetSourceParameter(&input, desktop)?;
    brush.cast()
}

// A fixed, single-input Direct2D graph. No named or animated properties.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Saturation {
    source: CompositionEffectSourceParameter,
}

impl IGraphicsEffectSource_Impl for Saturation_Impl {}

impl IGraphicsEffect_Impl for Saturation_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }

    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Saturation_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(CLSID_D2D1Saturation)
    }

    fn GetNamedPropertyMapping(
        &self,
        _: &PCWSTR,
        _: *mut u32,
        _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        Err(E_INVALIDARG.into())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        if index != D2D1_SATURATION_PROP_SATURATION.0 as u32 {
            return Err(E_BOUNDS.into());
        }
        PropertyValue::CreateSingle(SATURATION)?.cast()
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index != 0 {
            return Err(E_BOUNDS.into());
        }
        self.source.cast()
    }
}
