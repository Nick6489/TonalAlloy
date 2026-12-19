// SPDX-License-Identifier: AGPL-3.0-only
//! Offers the factory presets to CLAP hosts, so that they are in the list of the host without the
//! editor. VST3 hosts look for files instead, which `examples/vst3_presets.rs` writes.

use crate::clap::{ID, MainThread, Shell};
use clack_extensions::preset_discovery::factory::{
    PresetDiscoveryFactoryImpl, PresetDiscoveryFactoryWrapper,
};
use clack_extensions::preset_discovery::indexer::{Indexer, IndexerInfo};
use clack_extensions::preset_discovery::metadata_receiver::MetadataReceiver;
use clack_extensions::preset_discovery::prelude::*;
use clack_extensions::preset_discovery::provider::{ProviderImpl, ProviderInstance};
use clack_plugin::entry::prelude::*;
use clack_plugin::prelude::*;
use std::ffi::{CStr, CString};
use tonal_alloy_preset::FACTORY;

/// What the library offers: the plugin and its presets.
pub struct Entries {
    plugin: SinglePluginEntry<Shell>,
    presets: PresetDiscoveryFactoryWrapper<Presets>,
}

impl Entry for Entries {
    fn new(path: Option<&CStr>) -> Result<Self, EntryLoadError> {
        // REAPER 7.86 only asks for presets if who offers them is called like the plugin
        let provider = ProviderDescriptor::new(ID, "Tonal Alloy Factory Presets");
        Ok(Self {
            plugin: SinglePluginEntry::new(path)?,
            presets: PresetDiscoveryFactoryWrapper::new(Presets {
                provider: provider.with_vendor(crate::VENDOR),
            }),
        })
    }

    fn declare_factories<'a>(&'a self, builder: &mut EntryFactories<'a>) {
        self.plugin.declare_factories(builder);
        builder.register_factory(&self.presets);
    }
}

struct Presets {
    provider: ProviderDescriptor,
}

impl PresetDiscoveryFactoryImpl for Presets {
    fn provider_count(&self) -> u32 {
        1
    }

    fn provider_descriptor(&self, index: u32) -> Option<&ProviderDescriptor> {
        (index == 0).then_some(&self.provider)
    }

    fn create_provider<'a>(
        &'a self,
        host: IndexerInfo<'a>,
        id: &CStr,
    ) -> Option<ProviderInstance<'a>> {
        (Some(id) == self.provider.id()).then(|| {
            ProviderInstance::new(host, &self.provider, |mut indexer: Indexer<'a>| {
                indexer.declare_location(LocationInfo {
                    name: c"Factory",
                    flags: Flags::IS_FACTORY_CONTENT,
                    location: Location::Plugin,
                })?;
                Ok(Provider)
            })
        })
    }
}

struct Provider;

impl ProviderImpl<'_> for Provider {
    fn get_metadata(
        &mut self,
        location: Location,
        receiver: &mut MetadataReceiver,
    ) -> Result<(), PluginError> {
        if location != Location::Plugin {
            return Err(PluginError::Message("the presets are in the plugin"));
        }
        let plugin = CString::new(ID)?;
        for preset in &FACTORY {
            let [name, id, purpose] = [preset.name, preset.id, preset.purpose].map(CString::new);
            receiver
                .begin_preset(Some(&name?), Some(&id?))?
                .add_plugin_id(UniversalPluginId::clap(&plugin))
                .set_description(&purpose?);
        }
        Ok(())
    }
}

impl PluginPresetLoadImpl for MainThread<'_> {
    fn load_from_location(&self, location: Location, id: Option<&CStr>) -> Result<(), PluginError> {
        let wanted = id.and_then(|id| id.to_str().ok());
        let preset = FACTORY.iter().find(|p| Some(p.id) == wanted);
        let Some(preset) = preset.filter(|_| location == Location::Plugin) else {
            return Err(PluginError::Message("there is no such preset"));
        };
        self.take_over(&preset.preset().changes);
        if let Some(host) = self.host().get_extension::<HostPresetLoad>() {
            host.loaded(self.host(), location, id);
        }
        Ok(())
    }
}
