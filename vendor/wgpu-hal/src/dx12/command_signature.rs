use once_cell::sync::OnceCell;
use windows::Win32::Graphics::Direct3D12;

use super::{RootIndex, SpecialConstants};
use crate::auxil::dxgi::result::HResult as _;

#[derive(Clone, Copy, Debug)]
pub(super) enum IndirectCall {
    Draw,
    DrawIndexed,
    DrawMesh,
    Dispatch,
}

impl IndirectCall {
    fn argument(self) -> (Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE, usize) {
        match self {
            Self::Draw => (
                Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE_DRAW,
                size_of::<wgt::DrawIndirectArgs>(),
            ),
            Self::DrawIndexed => (
                Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED,
                size_of::<wgt::DrawIndexedIndirectArgs>(),
            ),
            Self::DrawMesh => (
                Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH,
                size_of::<wgt::DispatchIndirectArgs>(),
            ),
            Self::Dispatch => (
                Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
                size_of::<wgt::DispatchIndirectArgs>(),
            ),
        }
    }
}

/// Command signatures created on their first indirect call, because drivers may
/// compile a shader for each one.
#[derive(Debug, Default)]
pub(super) struct CommandSignatures {
    special_constants: Option<(Direct3D12::ID3D12RootSignature, RootIndex)>,
    created: [OnceCell<Direct3D12::ID3D12CommandSignature>; 4],
}

impl CommandSignatures {
    pub(super) fn updating_special_constants(
        root_signature: Direct3D12::ID3D12RootSignature,
        root_index: RootIndex,
    ) -> Self {
        Self {
            special_constants: Some((root_signature, root_index)),
            created: Default::default(),
        }
    }

    pub(super) fn get(
        &self,
        device: &Direct3D12::ID3D12Device,
        call: IndirectCall,
    ) -> Result<&Direct3D12::ID3D12CommandSignature, crate::DeviceError> {
        self.created[call as usize].get_or_try_init(|| self.create(device, call))
    }

    fn create(
        &self,
        device: &Direct3D12::ID3D12Device,
        call: IndirectCall,
    ) -> Result<Direct3D12::ID3D12CommandSignature, crate::DeviceError> {
        let (call_type, call_size) = call.argument();
        let call_argument = Direct3D12::D3D12_INDIRECT_ARGUMENT_DESC {
            Type: call_type,
            ..Default::default()
        };
        let with_constants;
        let (root_signature, arguments, byte_stride) = match &self.special_constants {
            Some((root_signature, root_index)) => {
                with_constants = [
                    Direct3D12::D3D12_INDIRECT_ARGUMENT_DESC {
                        Type: Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT,
                        Anonymous: Direct3D12::D3D12_INDIRECT_ARGUMENT_DESC_0 {
                            Constant: Direct3D12::D3D12_INDIRECT_ARGUMENT_DESC_0_1 {
                                RootParameterIndex: *root_index,
                                DestOffsetIn32BitValues: 0,
                                Num32BitValuesToSet: 3,
                            },
                        },
                    },
                    call_argument,
                ];
                (
                    Some(root_signature),
                    &with_constants[..],
                    size_of::<SpecialConstants>() + call_size,
                )
            }
            None => (None, core::slice::from_ref(&call_argument), call_size),
        };
        let mut signature = None;
        unsafe {
            device.CreateCommandSignature(
                &Direct3D12::D3D12_COMMAND_SIGNATURE_DESC {
                    ByteStride: byte_stride as u32,
                    NumArgumentDescs: arguments.len() as u32,
                    pArgumentDescs: arguments.as_ptr(),
                    NodeMask: 0,
                },
                root_signature,
                &mut signature,
            )
        }
        .into_device_result("Command signature creation")?;
        signature.ok_or(crate::DeviceError::Unexpected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Adapter as _, Device as _, Instance as _};

    #[test]
    fn a_pipeline_layout_creates_a_command_signature_only_for_the_indirect_call_it_serves() {
        let instance = unsafe {
            crate::dx12::Instance::init(&crate::InstanceDescriptor {
                name: "command signatures",
                flags: wgt::InstanceFlags::empty(),
                memory_budget_thresholds: Default::default(),
                backend_options: Default::default(),
                telemetry: None,
                display: None,
            })
        }
        .unwrap();
        let exposed = unsafe { instance.enumerate_adapters(None) }.remove(0);
        let open = unsafe {
            exposed.adapter.open(
                wgt::Features::empty(),
                &wgt::Limits::downlevel_defaults(),
                &wgt::MemoryHints::default(),
            )
        }
        .unwrap();
        let layout = unsafe {
            open.device
                .create_pipeline_layout(&crate::PipelineLayoutDescriptor {
                    label: None,
                    flags: crate::PipelineLayoutFlags::all(),
                    bind_group_layouts: &[],
                    immediate_size: 0,
                })
        }
        .unwrap();
        let constants = layout.shared.special_constants.unwrap();
        let signatures = constants.indirect_cmd_signatures.unwrap();
        let created = || signatures.created.each_ref().map(|cell| cell.get().is_some());
        assert_eq!(created(), [false; 4]);
        signatures.get(&open.device.raw, IndirectCall::Dispatch).unwrap();
        assert_eq!(created(), [false, false, false, true]);
    }
}
