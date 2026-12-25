use super::*;
use crate::syntax::TypeParam;
struct Bytes<'a>(&'a [u8]);
impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }
    fn u16(&mut self) -> Option<usize> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?) as usize)
    }
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn type_parameters(&mut self) -> Option<Vec<TypeParam>> {
        let mut params = vec![];
        if self.0.first() != Some(&b'<') {
            return Some(params);
        }
        self.take(1)?;
        while *self.0.first()? != b'>' {
            let count = self.0.iter().position(|&b| b == b':')?;
            let name = std::str::from_utf8(self.take(count)?).ok()?.to_owned();
            let mut bounds = vec![];
            while self.0.first() == Some(&b':') {
                self.take(1)?;
                if self.0.first() != Some(&b':') {
                    bounds.push(self.ty(0)?)
                }
            }
            params.push(TypeParam {
                token: usize::MAX,
                name,
                bounds,
                lower: None,
                variance: 0,
            });
        }
        self.take(1)?;
        Some(params)
    }
    fn class_signature(&mut self) -> Option<(Vec<TypeParam>, Vec<String>)> {
        let params = self.type_parameters()?;
        let mut parents = vec![];
        while !self.0.is_empty() {
            parents.push(self.ty(0)?)
        }
        Some((params, parents))
    }
    fn method(&mut self) -> Option<(Vec<String>, String)> {
        let start = self.0.iter().position(|&x| x == b'(')?;
        self.take(start + 1)?;
        let mut args = vec![];
        while *self.0.first()? != b')' {
            args.push(self.ty(0)?)
        }
        self.take(1)?;
        Some((args, self.ty(0)?))
    }
    fn ty(&mut self, depth: usize) -> Option<String> {
        if depth > 40 {
            return None;
        }
        let mut arrays = 0;
        while self.0.first() == Some(&b'[') {
            self.take(1)?;
            arrays += 1;
            if arrays > 255 {
                return None;
            }
        }
        let base = match self.take(1)?[0] {
            b'V' => "void".into(),
            b'Z' => "boolean".into(),
            b'B' => "byte".into(),
            b'C' => "char".into(),
            b'S' => "short".into(),
            b'I' => "int".into(),
            b'J' => "long".into(),
            b'F' => "float".into(),
            b'D' => "double".into(),
            b'*' => "?".into(),
            b'+' => format!("? extends {}", self.ty(depth + 1)?),
            b'-' => format!("? super {}", self.ty(depth + 1)?),
            b'L' | b'T' => {
                let mut out = String::new();
                loop {
                    let n = self.0.iter().position(|&b| matches!(b, b';' | b'<'))?;
                    out.push_str(&std::str::from_utf8(self.take(n)?).ok()?.replace('/', "."));
                    if self.take(1)?[0] == b';' {
                        break;
                    }
                    let mut types = vec![];
                    while *self.0.first()? != b'>' {
                        types.push(self.ty(depth + 1)?)
                    }
                    self.take(1)?;
                    out.push('<');
                    out.push_str(&types.join(", "));
                    out.push('>');
                }
                out
            }
            _ => return None,
        };
        Some(base + &"[]".repeat(arrays))
    }
}
pub fn descriptor(s: &str) -> Option<(Vec<String>, String)> {
    Bytes(s.as_bytes()).method()
}
use super::metadata::Metadata;
use crate::syntax::Param;
use std::borrow::Cow;

struct Pool<'a> {
    text: Vec<Option<Cow<'a, str>>>,
    refs: Vec<u32>,
}
impl<'a> Pool<'a> {
    fn parse(b: &mut Bytes<'a>) -> Option<Self> {
        let count = b.u16()?;
        let mut cp = Self {
            text: vec![None; count],
            refs: vec![0; count],
        };
        let mut i = 1;
        while i < count {
            match b.byte()? {
                1 => {
                    let n = b.u16()?;
                    cp.text[i] = cesu8::from_java_cesu8(b.take(n)?).ok();
                }
                3 | 4 | 9..=12 | 17 | 18 => cp.refs[i] = b.u32()?,
                5 | 6 => {
                    b.take(8)?;
                    i += 1;
                }
                7 | 8 | 16 | 19 | 20 => cp.refs[i] = b.u16()? as u32,
                15 => {
                    b.take(3)?;
                }
                _ => return None,
            }
            i += 1;
        }
        Some(cp)
    }
    fn text(&self, i: usize) -> Option<&str> {
        self.text.get(i)?.as_deref()
    }
    // Only the straight-line entry prefix is unconditional. A handler
    // could swallow an NPE, so skip methods with exception tables.
    fn checked_slots(&self, mut body: Bytes<'_>) -> Option<u64> {
        body.take(4)?; // max_stack and max_locals (JVMS 4.7.3)
        let size = body.u32()? as usize;
        let mut code = Bytes(body.take(size)?);
        if body.u16()? != 0 {
            return None;
        }
        let mut checked = 0;
        loop {
            let slot = match code.byte() {
                Some(n @ 0x2a..=0x2d) => n - 0x2a, // aload_N
                Some(0x19) => code.byte()?,
                _ => break,
            };
            let message = match code.byte()? {
                0xb8 => false,
                op @ (0x12 | 0x13) => {
                    // ldc[_w] then invokestatic
                    code.take(if op == 0x12 { 1 } else { 2 })?;
                    if code.byte()? != 0xb8 {
                        break;
                    }
                    true
                }
                _ => break,
            };
            let method = *self.refs.get(code.u16()?)?;
            let owner = self.reference((method >> 16) as usize)?;
            let info = *self.refs.get((method & 0xffff) as usize)?;
            let name = self.text((info >> 16) as usize)?;
            let desc = self.text((info & 0xffff) as usize)?;
            let simple = "(Ljava/lang/Object;)Ljava/lang/Object;";
            let named = "(Ljava/lang/Object;Ljava/lang/String;)Ljava/lang/Object;";
            if owner != "java/util/Objects"
                || name != "requireNonNull"
                || desc != if message { named } else { simple }
            {
                break;
            }
            checked |= 1u64.checked_shl(slot.into()).unwrap_or_default();
            if code.byte() != Some(0x57) {
                break;
            } // pop, then another check
        }
        Some(checked)
    }
    fn reference(&self, i: usize) -> Option<&str> {
        self.text(*self.refs.get(i)? as usize)
    }
}

#[derive(Default)]
struct Attributes<'a> {
    signature: Option<&'a str>,
    source: Option<&'a str>,
    outer: Option<&'a str>,
    nested: bool,
    checked: u64,
    locals: Option<&'a [u8]>,
    flags: Flags,
    params: Vec<Param>,
    throws: Vec<String>,
    metadata: Metadata,
}
impl<'a> Attributes<'a> {
    fn class_flags(&self, mut flags: Flags) -> Flags {
        if self.nested {
            // Protected member classes can have ACC_PUBLIC in their
            // class header. InnerClasses holds the Java access modifier.
            flags.remove(Flags::ACCESS);
        }
        flags | self.flags
    }
    // javac -g, scalac and kotlinc often retain the debugger's slot names
    // even when the optional MethodParameters attribute is omitted.
    fn local_table(mut body: Bytes<'a>, cp: &Pool<'_>) -> Option<&'a [u8]> {
        body.take(4)?;
        let n = body.u32()? as usize;
        body.take(n)?;
        let n = body.u16()?;
        body.take(8 * n)?;
        for _ in 0..body.u16()? {
            let name = cp.text(body.u16()?)?;
            let n = body.u32()? as usize;
            let data = body.take(n)?;
            if name == "LocalVariableTable" {
                return Some(data);
            }
        }
        None
    }
    fn parameter_names(&mut self, cp: &Pool<'_>, args: &[String], static_: bool) -> Option<()> {
        let mut data = Bytes(self.locals?);
        if args.is_empty()
            || self.params.len() == args.len() && self.params.iter().all(|p| p.name.is_some())
        {
            return Some(());
        }
        // Slots 0..255 cover the largest legal descriptor. A later local
        // variable can reuse the same slot, so consider method entry only.
        let mut names = [0; 256];
        for _ in 0..data.u16()? {
            let start = data.u16()?;
            let len = data.u16()?;
            let name = data.u16()?;
            data.take(2)?;
            let slot = data.u16()?;
            if start == 0 && len > 0 && slot < names.len() {
                names[slot] = name
            }
        }
        self.params.resize(args.len(), Param::default());
        let mut slot = usize::from(!static_);
        for (p, ty) in self.params.iter_mut().zip(args) {
            if p.name.is_none() {
                p.name = cp.text(*names.get(slot)?).map(str::to_owned)
            }
            slot += if matches!(ty.as_str(), "long" | "double") {
                2
            } else {
                1
            };
        }
        Some(())
    }
    fn parse(b: &mut Bytes<'a>, cp: &'a Pool<'_>, class: usize) -> Option<Self> {
        let mut attrs = Attributes::default();
        for _ in 0..b.u16()? {
            let tag = cp.text(b.u16()?)?;
            let n = b.u32()? as usize;
            let mut field = Bytes(b.take(n)?);
            match tag {
                "Code" => {
                    attrs.locals = Self::local_table(Bytes(field.0), cp);
                    attrs.checked = cp.checked_slots(field).unwrap_or_default();
                }
                "Signature" => attrs.signature = cp.text(field.u16()?),
                "SourceFile" => attrs.source = cp.text(field.u16()?),
                "Exceptions" => {
                    let mut budget = 65536usize;
                    for _ in 0..field.u16()? {
                        let name = cp.reference(field.u16()?)?;
                        budget = budget.checked_sub(name.len() + 1)?;
                        attrs.throws.push(name.replace('/', "."));
                    }
                }
                "InnerClasses" if class != 0 => {
                    for _ in 0..field.u16()? {
                        let inner = field.u16()?;
                        let outer = field.u16()?;
                        field.take(2)?;
                        let flags = Flags::from_bits_truncate(field.u16()? as u64);
                        if inner == class && outer != 0 {
                            attrs.nested = true;
                            attrs.flags |= flags;
                            if !flags.contains(Flags::STATIC) {
                                attrs.outer = cp.reference(outer);
                            }
                        }
                    }
                }
                "Deprecated" => attrs.flags |= Flags::DEPRECATED,
                "Record" => attrs.flags |= Flags::RECORD,
                "PermittedSubclasses" => attrs.flags |= Flags::SEALED,
                "TASTY" => attrs.metadata.tasty = true,
                "MethodParameters" => {
                    let count = field.byte()? as usize;
                    attrs.params.resize(count, Param::default());
                    for p in &mut attrs.params {
                        p.name = cp.text(field.u16()?).map(str::to_owned);
                        field.take(2)?;
                    }
                }
                "RuntimeVisibleAnnotations" | "RuntimeInvisibleAnnotations" => {
                    for _ in 0..field.u16()? {
                        attrs.flags |= annotation(&mut field, cp, &mut attrs.metadata, 0)?;
                    }
                }
                "RuntimeVisibleTypeAnnotations" | "RuntimeInvisibleTypeAnnotations"
                    if class == 0 =>
                {
                    // JVMS 4.7.20. The annotation is on the reference only
                    // for an empty type_path. A nested type argument or array
                    // element says nothing about the containing object.
                    for _ in 0..field.u16()? {
                        let target = field.byte()?;
                        let index = match target {
                            0x01 | 0x16 => field.byte()? as usize,
                            0x12 | 0x17 => field.u16()?,
                            0x13..=0x15 => 0,
                            _ => break,
                        };
                        let path = field.byte()? as usize;
                        field.take(2 * path)?;
                        let flags = annotation(&mut field, cp, &mut Metadata::default(), 0)?
                            & (Flags::NULLABLE | Flags::NOT_NULL);
                        if path != 0 || flags.is_empty() {
                            continue;
                        }
                        match target {
                            0x13 | 0x14 => attrs.flags |= flags,
                            0x16 => {
                                attrs
                                    .params
                                    .resize(attrs.params.len().max(index + 1), Param::default());
                                attrs.params[index].nullable =
                                    Some(flags.contains(Flags::NULLABLE));
                            }
                            _ => (),
                        }
                    }
                }
                "RuntimeInvisibleParameterAnnotations" | "RuntimeVisibleParameterAnnotations" => {
                    let count = field.byte()? as usize;
                    attrs
                        .params
                        .resize(count.max(attrs.params.len()), Param::default());
                    for param in &mut attrs.params[..count] {
                        for _ in 0..field.u16()? {
                            let flags = annotation(&mut field, cp, &mut attrs.metadata, 0)?;
                            param.will_close |= flags.contains(Flags::WILL_CLOSE);
                            if flags.intersects(Flags::NULLABLE | Flags::NOT_NULL) {
                                param.nullable = Some(flags.contains(Flags::NULLABLE));
                            }
                        }
                    }
                }
                _ => (),
            }
        }
        Some(attrs)
    }
}

fn annotation(b: &mut Bytes<'_>, cp: &Pool<'_>, meta: &mut Metadata, depth: u8) -> Option<Flags> {
    if depth > 32 {
        return None;
    }
    let ann = cp.text(b.u16()?)?;
    let mut flags = match ann.rsplit('/').next()? {
        "Nullable;" | "CheckForNull;" => Flags::NULLABLE,
        "NotNull;" | "NonNull;" | "Nonnull;" => Flags::NOT_NULL,
        "Deprecated;" => Flags::DEPRECATED,
        "NonNullApi;" if ann == "Lorg/springframework/lang/NonNullApi;" => Flags::NON_NULL_API,
        "NonNullFields;" if ann == "Lorg/springframework/lang/NonNullFields;" => {
            Flags::NON_NULL_FIELDS
        }
        "NullMarked;" if ann == "Lorg/jspecify/annotations/NullMarked;" => Flags::NULL_MARKED,
        "NullUnmarked;" if ann == "Lorg/jspecify/annotations/NullUnmarked;" => Flags::NULL_UNMARKED,
        "WillClose;" if ann == "Ljavax/annotation/WillClose;" => Flags::WILL_CLOSE,
        "MustBeClosed;" if ann == "Lcom/google/errorprone/annotations/MustBeClosed;" => {
            Flags::MUST_CLOSE
        }
        "PreviewFeature;" | "PreviewFeature+Annotation;" if ann.starts_with("Ljdk/internal/") => {
            Flags::PREVIEW
        }
        "InlineOnly;" if ann == "Lkotlin/internal/InlineOnly;" => Flags::INLINE_ONLY,
        "LowPriorityInOverloadResolution;"
            if ann == "Lkotlin/internal/LowPriorityInOverloadResolution;" =>
        {
            Flags::LOW_PRIORITY
        }
        _ => Flags::empty(),
    };
    let capture = matches!(
        ann,
        "Lkotlin/Metadata;"
            | "Lscala/reflect/ScalaSignature;"
            | "Lscala/reflect/ScalaLongSignature;"
    );
    for _ in 0..b.u16()? {
        let name = cp.text(b.u16()?)?;
        if depth == 0
            && matches!(
                ann,
                "Lorg/jetbrains/annotations/Contract;" | "Lorg/springframework/lang/Contract;"
            )
            && name == "value"
            && b.0.first() == Some(&b's')
        {
            b.take(1)?;
            meta.contract = Some(cp.text(b.u16()?)?.into());
            continue;
        }
        if depth == 0
            && ann == "Ljava/lang/annotation/Target;"
            && name == "value"
            && b.0.first() == Some(&b'[')
        {
            b.take(1)?;
            for _ in 0..b.u16()? {
                if b.byte()? != b'e' {
                    return None;
                }
                let ty = cp.text(b.u16()?)?;
                let tag = cp.text(b.u16()?)?;
                if ty == "Ljava/lang/annotation/ElementType;" && tag == "TYPE_USE" {
                    flags |= Flags::TYPE_USE;
                }
            }
            continue;
        }
        if depth == 0
            && ann == "Lkotlin/DeprecatedSinceKotlin;"
            && name == "hiddenSince"
            && b.0.first() == Some(&b's')
        {
            b.take(1)?;
            // All supported language levels are at least Kotlin 2.0.
            let since = cp.text(b.u16()?)?;
            if since.starts_with("1.") || since == "2.0" {
                flags |= Flags::KOTLIN_HIDDEN;
            }
            continue;
        }
        if depth == 0
            && ann == "Lkotlin/Deprecated;"
            && name == "level"
            && b.0.first() == Some(&b'e')
        {
            b.take(3)?;
            if cp.text(b.u16()?)? == "HIDDEN" {
                flags |= Flags::KOTLIN_HIDDEN
            }
            continue;
        }
        if flags.contains(Flags::PREVIEW) && name == "reflective" {
            if b.byte()? != b'Z' {
                return None;
            }
            if *cp.refs.get(b.u16()?)? != 0 {
                flags.remove(Flags::PREVIEW);
            }
            continue;
        }
        element(b, cp, meta, if capture { name } else { "" }, depth + 1)?;
    }
    Some(flags)
}

fn element(
    b: &mut Bytes<'_>,
    cp: &Pool<'_>,
    meta: &mut Metadata,
    key: &str,
    depth: u8,
) -> Option<()> {
    if depth > 32 {
        return None;
    }
    match b.byte()? {
        b'e' => {
            b.take(4)?;
        }
        b'@' => {
            annotation(b, cp, meta, depth)?;
        }
        b'[' => {
            for _ in 0..b.u16()? {
                element(b, cp, meta, key, depth + 1)?
            }
        }
        b's' => {
            let s = cp.text(b.u16()?)?;
            match key {
                "d1" | "bytes" => meta.data.push_str(s),
                "d2" => meta.strings.push(s.to_owned()),
                _ => (),
            }
        }
        b'I' => {
            let value = *cp.refs.get(b.u16()?)?;
            match key {
                "k" => meta.kind = value,
                "mv" => meta.version.push(value),
                _ => (),
            }
        }
        _ => {
            b.take(2)?;
        }
    }
    Some(())
}

#[derive(Debug, Default)]
pub struct BinaryClass {
    pub(super) surface: Vec<Method>,
    pub aliases: Vec<Method>,
    pub(super) pickle: Option<Vec<u8>>,
    pub flags: Flags,
    pub types: Vec<TypeParam>,
    pub members: Vec<Method>,
    pub parents: Vec<String>,
    pub scala_parents: Option<Vec<String>>,
    pub(super) inner: Option<Vec<TypeParam>>,
    pub source: Option<String>,
    pub metadata: Option<String>,
    pub major: u16,
}
impl BinaryClass {
    pub fn parameters(&self, lang: crate::text::Lang) -> &[TypeParam] {
        if lang == crate::text::Lang::Scala
            && let Some(params) = &self.inner
        {
            return params;
        }
        &self.types
    }

    pub fn supertypes(&self, lang: crate::text::Lang) -> &[String] {
        if lang == crate::text::Lang::Scala {
            self.scala_parents.as_ref().unwrap_or(&self.parents)
        } else {
            &self.parents
        }
    }
    pub fn api(&self, lang: crate::text::Lang) -> &[Method] {
        if !self.surface.is_empty()
            && (lang == crate::text::Lang::Scala && self.flags.contains(Flags::SCALA)
                || lang == crate::text::Lang::Kotlin && self.flags.contains(Flags::KOTLIN))
        {
            &self.surface
        } else {
            &self.members
        }
    }
}
// Walk member headers without decoding descriptors, code or annotations.
fn headers(b: &mut Bytes<'_>, mut visit: impl FnMut(bool, usize, usize)) -> Option<()> {
    for field in [true, false] {
        for _ in 0..b.u16()? {
            let bits = b.u16()?;
            let name = b.u16()?;
            b.take(2)?;
            visit(field, bits, name);
            for _ in 0..b.u16()? {
                b.take(2)?;
                let len = b.u32()? as usize;
                b.take(len)?;
            }
        }
    }
    Some(())
}
pub(super) fn index_headers(bytes: &[u8], mut add: impl FnMut(Header<'_>)) -> Option<()> {
    let mut b = Bytes(bytes);
    if b.u32()? != 0xcafebabe {
        return None;
    }
    b.take(4)?;
    let cp = Pool::parse(&mut b)?;
    let class = Flags::from_bits_truncate(b.u16()? as u64);
    if class.intersects(Flags::SYNTHETIC | Flags::PRIVATE) {
        return None;
    }
    b.take(2)?;
    let parent = b.u16()?;
    if let Some(name) = cp.reference(parent).filter(|s| *s != "java/lang/Object") {
        add(Header::Extends(name));
    }
    for _ in 0..b.u16()? {
        add(Header::Extends(cp.reference(b.u16()?)?));
    }
    headers(&mut b, |field, bits, index| {
        let flags = Flags::from_bits_truncate(bits as u64);
        if flags.contains(Flags::STATIC)
            && !flags.intersects(Flags::SYNTHETIC | Flags::PRIVATE)
            && let Some(name) = cp.text(index)
            && !name.starts_with('<')
        {
            add(Header::Static(field, name));
        }
    })
}
pub(super) fn access(bytes: &[u8]) -> Option<Flags> {
    let mut b = Bytes(bytes);
    if b.u32()? != 0xcafebabe {
        return None;
    }
    b.take(4)?;
    let cp = Pool::parse(&mut b)?;
    let flags = Flags::from_bits_truncate(b.u16()? as u64);
    let this = b.u16()?;
    let inner = cp.reference(this)?.contains('$');
    // Top-level, non-preview classes need no member or attribute reads.
    let mut flags = flags;
    if cp
        .text
        .iter()
        .flatten()
        .any(|s| s.starts_with("Ljdk/internal/") && s.contains("PreviewFeature"))
    {
        flags |= Flags::MAY_HAVE_PREVIEW;
    } else if !inner
        && !cp
            .text
            .iter()
            .flatten()
            .any(|s| s.starts_with("Lorg/jspecify/annotations/Null"))
    {
        return Some(flags);
    }
    b.take(2)?;
    let interfaces = b.u16()?;
    b.take(interfaces * 2)?;
    headers(&mut b, |_, _, _| {})?;
    let attrs = Attributes::parse(&mut b, &cp, this)?;
    // A dollar in a filename alone does not establish a member class.
    if inner && !attrs.nested {
        return Some(Flags::SYNTHETIC);
    }
    Some(attrs.class_flags(flags))
}
pub(super) fn parse(bytes: &[u8], owner: &str) -> Option<BinaryClass> {
    let mut b = Bytes(bytes);
    if b.u32()? != 0xcafebabe {
        return None;
    }
    b.take(2)?;
    let major = b.u16()? as u16;
    let cp = Pool::parse(&mut b)?;
    let flags = Flags::from_bits_truncate(b.u16()? as u64);
    let index = b.u16()?;
    if cp.reference(index)?.replace('/', ".") != owner {
        return None;
    }
    let parent = b.u16()?;
    let count = b.u16()?;
    let mut parents = vec![];
    for i in 0..=count {
        let idx = if i == 0 { parent } else { b.u16()? };
        if idx != 0 {
            parents.push(cp.reference(idx)?.replace('/', "."))
        }
    }
    let mut members = vec![];
    for field in [true, false] {
        for _ in 0..b.u16()? {
            let bits = b.u16()?;
            let name = cp.text(b.u16()?)?;
            let desc = cp.text(b.u16()?)?;
            let mut attrs = Attributes::parse(&mut b, &cp, 0)?;
            if bits & 2 != 0 && !attrs.flags.contains(Flags::INLINE_ONLY)
                || bits & 0x1000 != 0 && (field || bits & 1 == 0 || name.ends_with("$default"))
                || !field && bits & 0x40 != 0
                || name == "<clinit>"
            {
                continue;
            }
            let decode = |s: &str| {
                let mut sig = Bytes(s.as_bytes());
                if field {
                    Some((vec![], sig.ty(0)?))
                } else {
                    sig.method()
                }
            };
            let (args, ret) = decode(desc)?;
            let generic = attrs.signature.and_then(decode);
            // The Exceptions attribute gives erased classes. A generic
            // signature can preserve a type variable in the throws clause.
            if let Some((_, list)) = attrs.signature.and_then(|s| s.split_once('^'))
                && let Some(throws) = list
                    .split('^')
                    .map(|ty| Bytes(ty.as_bytes()).ty(0))
                    .collect::<Option<Vec<_>>>()
                && throws.len() == attrs.throws.len()
            {
                attrs.throws = throws;
            }
            let types = attrs
                .signature
                .and_then(|s| Bytes(s.as_bytes()).type_parameters())
                .unwrap_or_default();
            let mut flags = Flags::from_bits_truncate(bits as u64) | attrs.flags;
            if field {
                flags.remove(Flags::VARARGS);
                flags |= Flags::FIELD
            } else {
                // Methods reuse the volatile bit for ACC_BRIDGE.
                flags.remove(Flags::VOLATILE);
            }
            let name = if name == "<init>" {
                flags |= Flags::CTOR;
                owner.rsplit(['.', '$']).next()?
            } else {
                name
            };
            attrs.parameter_names(&cp, &args, flags.contains(Flags::STATIC));
            if attrs.checked != 0 {
                let mut slot = u32::from(!flags.contains(Flags::STATIC));
                attrs.params.resize(args.len(), Param::default());
                for (p, ty) in attrs.params.iter_mut().zip(&args) {
                    p.checked = attrs
                        .checked
                        .checked_shr(slot)
                        .is_some_and(|bits| bits & 1 != 0);
                    slot += if matches!(ty.as_str(), "long" | "double") {
                        2
                    } else {
                        1
                    };
                }
            }
            members.push(Method {
                owner: owner.into(),
                name: name.into(),
                args,
                types,
                result: ret,
                generic,
                flags,
                token: usize::MAX,
                params: attrs.params,
                throws: attrs.throws.into_boxed_slice(),
                contract: attrs.metadata.contract,
                ..Method::default()
            });
        }
    }
    let attrs = Attributes::parse(&mut b, &cp, index)?;
    if attrs.metadata.kind == 0 {
        members.retain(|m| !m.flags.contains(Flags::SYNTHETIC));
    }
    let (types, parents) = attrs
        .signature
        .and_then(|s| Bytes(s.as_bytes()).class_signature())
        .unwrap_or((vec![], parents));
    let mut class = BinaryClass {
        surface: vec![],
        aliases: vec![],
        pickle: None,
        flags: attrs.class_flags(flags),
        parents,
        scala_parents: None,
        inner: None,
        types,
        members,
        source: attrs.source.map(str::to_owned),
        metadata: None,
        major,
    };
    attrs.metadata.apply(&mut class, owner);
    // Keep the enclosing instance in the erased JVM descriptor. The
    // Java source signature omits it, even without a Signature attribute.
    if let Some(outer) = attrs.outer {
        if class.flags.contains(Flags::SCALA) {
            class.inner = Some(class.types.clone());
        }
        let outer = outer.replace('/', ".");
        for m in class
            .members
            .iter_mut()
            .filter(|m| m.flags.contains(Flags::CTOR) && m.args.first() == Some(&outer))
        {
            if m.params.len() == m.args.len() {
                m.params.remove(0);
            }
            let (params, _) = m
                .generic
                .get_or_insert_with(|| (m.args.clone(), m.result.clone()));
            if params.len() == m.args.len() {
                params.remove(0);
            }
        }
    }
    Some(class)
}
#[test]
fn rejects_truncated_data() {
    for size in 0..128 {
        assert!(parse(&vec![0; size], "Broken").is_none())
    }
}

#[test]
fn nested_signature() {
    let (args, result) = Bytes(
        b"<T:Ljava/lang/Object;>(Ljava/util/List<+TT;>;[I)Ljava/util/Map<Ljava/lang/String;TT;>;",
    )
    .method()
    .unwrap();
    assert_eq!(args, ["java.util.List<? extends T>", "int[]"]);
    assert_eq!(result, "java.util.Map<java.lang.String, T>");
    assert!(Bytes(b"(I)Ljava/util/List<").method().is_none());
}

pub(super) fn module(bytes: &[u8]) -> Option<crate::modules::Module> {
    let mut b = Bytes(bytes);
    if b.u32()? != 0xcafebabe {
        return None;
    }
    b.take(4)?;
    let cp = Pool::parse(&mut b)?;
    b.take(6)?;
    if b.u16()? != 0 || b.u16()? != 0 || b.u16()? != 0 {
        return None;
    }
    for _ in 0..b.u16()? {
        let tag = cp.text(b.u16()?)?;
        let size = b.u32()? as usize;
        let mut data = Bytes(b.take(size)?);
        if tag != "Module" {
            continue;
        }
        let name = cp.reference(data.u16()?)?.into();
        let mut m = crate::modules::Module {
            name,
            ..Default::default()
        };
        data.take(4)?;
        for _ in 0..data.u16()? {
            let dep = cp.reference(data.u16()?)?.into();
            let transitive = data.u16()? & 32 != 0;
            data.take(2)?;
            m.requires.push((dep, transitive))
        }
        for _ in 0..data.u16()? {
            let pkg = cp.reference(data.u16()?)?.replace('/', ".");
            data.take(2)?;
            let mut to = vec![];
            for _ in 0..data.u16()? {
                to.push(cp.reference(data.u16()?)?.into())
            }
            m.exports.insert(pkg, to);
        }
        return Some(m);
    }
    None
}
