//! Tabelas de campos das caixas ISO-BMFF/QuickTime. Acrescentar uma caixa é
//! acrescentar uma entrada em `spec`; não há código por caixa.
//! Nomes de campos seguem a ISO/IEC 14496-12 e a especificação QuickTime.

/// Tipo de campo. Todos big-endian.
#[derive(Clone, Copy)]
pub enum F {
    /// `version` (1 byte) + `flags` (3 bytes) de uma FullBox.
    VerFlags,
    U8,
    U16,
    U32,
    I16,
    I32,
    /// Texto terminado em NUL (o NUL é consumido; sem NUL, vai até o fim da caixa).
    CStr,
    /// 32 bits se version = 0, 64 bits se version = 1.
    VU,
    /// Como `VU`, interpretado como segundos desde 1904-01-01 UTC.
    VTime,
    /// Ponto fixo 16.16 e 8.8.
    Fx1616,
    Fx88,
    FourCC,
    /// Lista de FourCC até o fim da caixa.
    FourCCRest,
    /// Código de idioma ISO-639-2 empacotado (ou código QuickTime).
    Lang,
    Bytes(u64),
    /// Bytes reservados: avançam sem gerar campo.
    Skip(u64),
    /// String Pascal em campo de tamanho fixo.
    PStr(u64),
    /// Nome até o fim da caixa: C string (ISO) ou Pascal (QuickTime).
    NameRest,
    /// Resto da caixa: texto se parecer texto, senão bytes.
    RestAuto,
}

pub type Spec = &'static [(&'static str, F)];

use F::*;

const FTYP: Spec = &[("major_brand", FourCC), ("minor_version", U32), ("compatible_brands", FourCCRest)];
const MVHD: Spec = &[
    ("", VerFlags),
    ("creation_time", VTime),
    ("modification_time", VTime),
    ("timescale", U32),
    ("duration", VU),
    ("rate", Fx1616),
    ("volume", Fx88),
    ("", Skip(10)),
    ("matrix", Bytes(36)),
    ("", Skip(24)),
    ("next_track_ID", U32),
];
const TKHD: Spec = &[
    ("", VerFlags),
    ("creation_time", VTime),
    ("modification_time", VTime),
    ("track_ID", U32),
    ("", Skip(4)),
    ("duration", VU),
    ("", Skip(8)),
    ("layer", I16),
    ("alternate_group", I16),
    ("volume", Fx88),
    ("", Skip(2)),
    ("matrix", Bytes(36)),
    ("width", Fx1616),
    ("height", Fx1616),
];
const MDHD: Spec = &[
    ("", VerFlags),
    ("creation_time", VTime),
    ("modification_time", VTime),
    ("timescale", U32),
    ("duration", VU),
    ("language", Lang),
    ("quality", U16),
];
const HDLR: Spec = &[
    ("", VerFlags),
    ("component_type", FourCC),
    ("handler_type", FourCC),
    ("manufacturer", FourCC),
    ("", Skip(8)),
    ("name", NameRest),
];
const VMHD: Spec = &[("", VerFlags), ("graphicsmode", U16), ("opcolor", Bytes(6))];
const SMHD: Spec = &[("", VerFlags), ("balance", Fx88)];
const FULL_COUNT: Spec = &[("", VerFlags), ("entry_count", U32)];
const STSZ: Spec = &[("", VerFlags), ("sample_size", U32), ("sample_count", U32)];
const MEHD: Spec = &[("", VerFlags), ("fragment_duration", VU)];
const TREX: Spec = &[
    ("", VerFlags),
    ("track_ID", U32),
    ("default_sample_description_index", U32),
    ("default_sample_duration", U32),
    ("default_sample_size", U32),
    ("default_sample_flags", U32),
];
const MFHD: Spec = &[("", VerFlags), ("sequence_number", U32)];
const TFHD: Spec = &[("", VerFlags), ("track_ID", U32)];
const TFDT: Spec = &[("", VerFlags), ("baseMediaDecodeTime", VU)];
const TRUN: Spec = &[("", VerFlags), ("sample_count", U32)];
const SIDX: Spec = &[
    ("", VerFlags),
    ("reference_ID", U32),
    ("timescale", U32),
    ("earliest_presentation_time", VU),
    ("first_offset", VU),
    ("", Skip(2)),
    ("reference_count", U16),
];
const PASP: Spec = &[("hSpacing", U32), ("vSpacing", U32)];
const BTRT: Spec = &[("bufferSizeDB", U32), ("maxBitrate", U32), ("avgBitrate", U32)];
const AVCC: Spec = &[
    ("configurationVersion", U8),
    ("AVCProfileIndication", U8),
    ("profile_compatibility", U8),
    ("AVCLevelIndication", U8),
];
const HVCC: Spec = &[
    ("configurationVersion", U8),
    ("general_profile_space_tier_idc", U8),
    ("general_profile_compatibility_flags", U32),
    ("general_constraint_indicator_flags", Bytes(6)),
    ("general_level_idc", U8),
];
const FRMA: Spec = &[("data_format", FourCC)];
// Propriedades de imagem HEIF/AVIF (ISO/IEC 23008-12), dentro de iprp/ipco.
const ISPE: Spec = &[("", VerFlags), ("image_width", U32), ("image_height", U32)];
const CLAP: Spec = &[
    ("cleanApertureWidthN", U32),
    ("cleanApertureWidthD", U32),
    ("cleanApertureHeightN", U32),
    ("cleanApertureHeightD", U32),
    ("horizOffN", I32),
    ("horizOffD", U32),
    ("vertOffN", I32),
    ("vertOffD", U32),
];
const AUXC: Spec = &[("", VerFlags), ("aux_type", CStr), ("aux_subtype", RestAuto)];
const URL: Spec = &[("", VerFlags), ("location", RestAuto)];
const REST: Spec = &[("content", RestAuto)];

/// Itens de metadados do iTunes (`ilst/<item>/data` etc.).
pub const ILST_DATA: Spec = &[("type_indicator", U32), ("locale", U32), ("value", RestAuto)];
pub const ILST_NAME: Spec = &[("", VerFlags), ("value", RestAuto)];
/// Texto de `udta` no estilo QuickTime (caixas `©xxx`).
pub const QT_TEXT: Spec = &[("text_size", U16), ("language", Lang), ("value", RestAuto)];

pub const SAMPLE_ENTRY: Spec = &[("", Skip(6)), ("data_reference_index", U16)];
pub const VISUAL_ENTRY: Spec = &[
    ("version", U16),
    ("revision", U16),
    ("vendor", FourCC),
    ("temporal_quality", U32),
    ("spatial_quality", U32),
    ("width", U16),
    ("height", U16),
    ("horizresolution", Fx1616),
    ("vertresolution", Fx1616),
    ("data_size", U32),
    ("frame_count", U16),
    ("compressorname", PStr(32)),
    ("depth", U16),
    ("color_table_id", I16),
];
pub const AUDIO_ENTRY: Spec = &[
    ("version", U16),
    ("revision", U16),
    ("vendor", FourCC),
    ("channelcount", U16),
    ("samplesize", U16),
    ("compression_id", I16),
    ("packet_size", U16),
    ("samplerate", Fx1616),
];

/// Caixas cujo conteúdo é apenas uma sequência de caixas filhas.
pub fn is_container(typ: &[u8; 4]) -> bool {
    matches!(
        typ,
        b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"dinf" | b"edts" | b"udta" | b"mvex"
            | b"moof" | b"traf" | b"mfra" | b"meco" | b"sinf" | b"schi" | b"tref" | b"gmhd"
            | b"wave" | b"tapt" | b"clip" | b"matt" | b"strk" | b"ipro" | b"iprp" | b"ipco"
    )
}

pub fn spec(typ: &[u8; 4]) -> Option<Spec> {
    Some(match typ {
        b"ftyp" | b"styp" => FTYP,
        b"mvhd" => MVHD,
        b"tkhd" => TKHD,
        b"mdhd" => MDHD,
        b"hdlr" => HDLR,
        b"vmhd" => VMHD,
        b"smhd" => SMHD,
        b"stts" | b"ctts" | b"stsc" | b"stco" | b"co64" | b"stss" | b"elst" => FULL_COUNT,
        b"stsz" => STSZ,
        b"mehd" => MEHD,
        b"trex" => TREX,
        b"mfhd" => MFHD,
        b"tfhd" => TFHD,
        b"tfdt" => TFDT,
        b"trun" => TRUN,
        b"sidx" => SIDX,
        b"pasp" => PASP,
        b"btrt" => BTRT,
        b"avcC" => AVCC,
        b"hvcC" => HVCC,
        b"frma" => FRMA,
        b"ispe" => ISPE,
        b"clap" => CLAP,
        b"auxC" => AUXC,
        b"url " => URL,
        b"free" | b"skip" => REST,
        _ => return None,
    })
}
