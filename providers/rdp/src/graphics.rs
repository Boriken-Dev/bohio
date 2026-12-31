//! The graphics pipeline channel (MS-RDPEGFX): what is announced on it, and what is told when the server sends
//! something else. The session draws what the channel's client composes.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::{DecodedFrame, DecoderError, DecoderResult, H264Decoder};
use ironrdp_egfx::pdu::{
    CapabilitiesV8Flags, CapabilitiesV10Flags, CapabilitiesV81Flags, CapabilitiesV103Flags,
    CapabilitiesV104Flags, CapabilitiesV107Flags, CapabilitySet, Codec1Type, GfxPdu,
};

/// Whether the server sent H.264, which was announced as not taken.
#[derive(Debug, Clone, Default)]
pub(crate) struct H264(Arc<AtomicBool>);

impl H264 {
    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub(crate) fn arrived(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The client of the channel. Its stand-in for a decoder is how a picture in AVC420 is heard of at all.
pub(crate) fn client(h264: &H264) -> GraphicsPipelineClient {
    GraphicsPipelineClient::new(
        Box::new(Handler(h264.clone())),
        Some(Box::new(NoDecoder(h264.clone()))),
    )
}

struct Handler(H264);

impl GraphicsPipelineHandler for Handler {
    /// Every version with AVC off. 10.1 is left out: it cannot say so.
    fn capabilities(&self) -> Vec<CapabilitySet> {
        let v104 = CapabilitiesV104Flags::AVC_DISABLED | CapabilitiesV104Flags::SMALL_CACHE;
        let v10 = CapabilitiesV10Flags::AVC_DISABLED | CapabilitiesV10Flags::SMALL_CACHE;
        vec![
            CapabilitySet::V10_7 {
                flags: CapabilitiesV107Flags::AVC_DISABLED | CapabilitiesV107Flags::SMALL_CACHE,
            },
            CapabilitySet::V10_6 { flags: v104 },
            CapabilitySet::V10_5 { flags: v104 },
            CapabilitySet::V10_4 { flags: v104 },
            CapabilitySet::V10_3 {
                flags: CapabilitiesV103Flags::AVC_DISABLED,
            },
            CapabilitySet::V10_2 { flags: v10 },
            CapabilitySet::V10 { flags: v10 },
            CapabilitySet::V8_1 {
                flags: CapabilitiesV81Flags::SMALL_CACHE,
            },
            CapabilitySet::V8 {
                flags: CapabilitiesV8Flags::SMALL_CACHE,
            },
        ]
    }

    /// AVC444 comes here, as there is no decoder that returns its planes.
    fn on_unhandled_pdu(&mut self, pdu: &GfxPdu) {
        if let GfxPdu::WireToSurface1(wire) = pdu
            && matches!(
                wire.codec_id,
                Codec1Type::Avc420 | Codec1Type::Avc444 | Codec1Type::Avc444v2
            )
        {
            self.0.set();
        }
    }
}

struct NoDecoder(H264);

impl H264Decoder for NoDecoder {
    fn decode(&mut self, _: &[u8]) -> DecoderResult<DecodedFrame> {
        self.0.set();
        Err(DecoderError::msg("H.264 is not decoded here"))
    }
}

#[cfg(test)]
mod tests {
    use ironrdp_core::encode_vec;
    use ironrdp_dvc::DvcProcessor as _;
    use ironrdp_egfx::pdu::{
        Avc420BitmapStream, CapabilitiesConfirmPdu, CreateSurfacePdu, PixelFormat,
        WireToSurface1Pdu,
    };
    use ironrdp_pdu::geometry::ExclusiveRectangle;

    use super::*;

    /// `pdu` as one ZGFX segment that is not compressed.
    fn segment(pdu: &GfxPdu) -> Vec<u8> {
        let mut bytes = vec![0xE0, 0x04];
        bytes.extend(encode_vec(pdu).unwrap());
        bytes
    }

    fn heard(codec_id: Codec1Type, bitmap_data: Vec<u8>) -> bool {
        let h264 = H264::default();
        let mut client = client(&h264);
        client.start(1).unwrap();
        let confirmed = CapabilitySet::V10_7 {
            flags: CapabilitiesV107Flags::AVC_DISABLED,
        };
        let surface = CreateSurfacePdu {
            surface_id: 1,
            width: 64,
            height: 64,
            pixel_format: PixelFormat::XRgb,
        };
        let drawn = WireToSurface1Pdu {
            surface_id: 1,
            codec_id,
            pixel_format: PixelFormat::XRgb,
            destination_rectangle: ExclusiveRectangle {
                left: 0,
                top: 0,
                right: 64,
                bottom: 64,
            },
            bitmap_data,
        };
        for pdu in [
            GfxPdu::CapabilitiesConfirm(CapabilitiesConfirmPdu::from_typed(&confirmed)),
            GfxPdu::CreateSurface(surface),
        ] {
            client.process(1, &segment(&pdu)).unwrap();
        }
        assert!(!h264.arrived());
        client
            .process(1, &segment(&GfxPdu::WireToSurface1(drawn)))
            .unwrap();
        h264.arrived()
    }

    #[test]
    fn h264_that_arrives_all_the_same_is_heard_of() {
        let stream = Avc420BitmapStream {
            rectangles: Vec::new(),
            quant_qual_vals: Vec::new(),
            data: &[0, 0, 0, 1],
        };
        assert!(heard(Codec1Type::Avc420, encode_vec(&stream).unwrap()));
        assert!(heard(Codec1Type::Avc444, vec![0; 8]));
        assert!(heard(Codec1Type::Avc444v2, vec![0; 8]));
    }
}
