//! Infer a type from its unresolved uses in the current Java compilation
//! unit. One code action creates at most one type. All proposals must bind.
use super::*;

struct Usage {
    interface: bool,
    annotation: bool,
    extends: bool,
    actuals: Vec<String>,
    constructor: Option<Vec<(String, String)>>,
}
impl Repairs<'_> {
    fn type_usage(&self, name: &str) -> Option<Usage> {
        let f = self.f;
        let t = &f.text;
        let view = self.w.java(f).filter(|v| !v.partial)?;
        let mut usage = Usage {
            interface: false,
            annotation: false,
            extends: false,
            actuals: vec![],
            constructor: None,
        };
        for (i, tok) in t.tokens.iter().enumerate() {
            if t.word(i) != name || t.word(i.wrapping_sub(1)) == "." {
                continue;
            }
            let n = node(f, &tok.bytes()).ok()?;
            let parent = n.parent()?;
            if parent.kind() == "marker_annotation" {
                usage.annotation = true;
                continue;
            }
            if n.kind() != "type_identifier" {
                continue;
            }
            let ty = if parent.kind() == "generic_type" && parent.named_child(0) == Some(n) {
                let args = arguments(child(parent, "type_arguments")?);
                if !args.is_empty() {
                    if !usage.actuals.is_empty() && usage.actuals.len() != args.len() {
                        return None;
                    }
                    let actuals = args
                        .iter()
                        .map(|arg| self.w.ty_at(f, i, &t.source[arg.byte_range()]))
                        .collect::<Vec<_>>();
                    if usage.actuals.is_empty() {
                        usage.actuals = actuals;
                    } else {
                        for (a, b) in usage.actuals.iter_mut().zip(actuals) {
                            if *a != b {
                                a.clear()
                            }
                        }
                    }
                }
                parent
            } else {
                n
            };
            let parent = ty.parent()?;
            match parent.kind() {
                "object_creation_expression" if parent.child_by_field_name("type") == Some(ty) => {
                    let args =
                        self.parameter_types(&view, parent.child_by_field_name("arguments")?)?;
                    if usage.constructor.as_ref().is_some_and(|prev| {
                        !prev.iter().map(|p| &p.0).eq(args.iter().map(|p| &p.0))
                    }) {
                        return None;
                    }
                    usage.constructor = Some(args);
                }
                "superclass" => usage.extends = true,
                "type_list"
                    if parent.parent().is_some_and(|p| {
                        matches!(p.kind(), "super_interfaces" | "extends_interfaces")
                    }) =>
                {
                    usage.interface = true
                }
                _ => (),
            }
        }
        Some(usage)
    }

    pub(super) fn new_type(&mut self, n: Node<'_>) -> Option<()> {
        let f = self.f;
        let t = &f.text;
        let n = match n.kind() {
            "generic_type" => n.named_child(0)?,
            "marker_annotation" | "annotation" => n.child_by_field_name("name")?,
            _ => n,
        };
        let name = &t.source[n.byte_range()];
        let at = t.index(n.start_byte());
        if !self.editable(f)
            || !identifier(name, Lang::Java)
            || !name.starts_with(char::is_uppercase)
            || t.word(at.wrapping_sub(1)) == "."
            || f.imports
                .iter()
                .any(|im| im.span.contains(&at) || f.import_name(im) == name)
            || self.w.class_name(f, name).is_some()
        {
            return None;
        }
        let usage = self.type_usage(name)?;
        let class = f.owner(at);
        let mut kinds = if usage.annotation {
            vec!["@interface"]
        } else if usage.interface {
            vec!["interface"]
        } else {
            vec!["class"]
        };
        if !usage.annotation && !usage.interface && !usage.extends {
            if usage.constructor.is_none() {
                kinds.push("interface");
                if usage.actuals.is_empty() {
                    kinds.push("enum")
                }
            }
            if self.w.libraries(f).release >= 16 {
                kinds.push("record")
            }
        }
        let names = (0..usage.actuals.len())
            .map(|i| match i {
                0 => "T".to_owned(),
                1 => "U".to_owned(),
                2 => "V".to_owned(),
                _ => format!("T{}", i + 1),
            })
            .collect::<Vec<_>>();
        let params = if names.is_empty() {
            String::new()
        } else {
            format!("<{}>", names.join(", "))
        };
        let nl = t.line_ending();
        let package = if f.pkg.is_empty() {
            String::new()
        } else {
            format!("package {};{nl}{nl}", f.pkg)
        };
        for inner in [true, false] {
            let args = usage
                .constructor
                .iter()
                .flatten()
                .map(|(ty, key)| {
                    let param = unique(
                        names
                            .iter()
                            .zip(&usage.actuals)
                            .filter(|(_, actual)| *actual == types::boxed(ty)),
                    );
                    let ty = if let Some((variable, _)) = param {
                        variable.clone()
                    } else if inner {
                        self.source_type(f, ty)
                    } else {
                        types::map_names(ty, |word, result| {
                            let (pkg, short) = word.rsplit_once('.').unwrap_or(("", word));
                            result.push_str(if pkg == f.pkg || pkg == "java.lang" {
                                short
                            } else {
                                word
                            })
                        })
                    };
                    format!("{ty} {key}")
                })
                .collect::<Vec<_>>()
                .join(", ");
            for kind in &kinds {
                let tail = match *kind {
                    "record" => format!("({args}) {{}}"),
                    "class" if !args.is_empty() => {
                        format!(" {{\n    public {name}({args}) {{}}\n}}")
                    }
                    _ => " {}".into(),
                };
                let decl = format!("{kind} {name}{params}{tail}");
                let title = if *kind == "@interface" {
                    "annotation"
                } else {
                    *kind
                };
                let mut patch = Patch::default();
                if inner {
                    let Some(owner) = class.filter(|c| {
                        c.body.contains(&at) && !c.flags.intersects(Flags::LOCAL | Flags::ENUM)
                    }) else {
                        continue;
                    };
                    let access = if owner.flags.contains(Flags::INTERFACE) {
                        ""
                    } else if *kind == "class" {
                        "private static "
                    } else {
                        "private "
                    };
                    patch.watch.insert(name.into());
                    patch.lexical = true;
                    f.insert_members(owner, vec![format!("{access}{decl}")], &mut patch)
                        .ok()?;
                    self.fixes
                        .push((format!("Create inner {title} '{name}'"), patch));
                } else {
                    let code = format!("{package}public {}{nl}", decl.replace('\n', nl));
                    if patch.create_type(self.w, f, name, code).is_some() {
                        self.fixes.push((format!("Create {title} '{name}'"), patch));
                    }
                }
            }
        }
        Some(())
    }
}
