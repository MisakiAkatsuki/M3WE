//! FXC binds a sampler argument to a concrete texture/sampler pair for
//! each call. Retain this at compile time rather than branching on an index
//! in the shader, where unrelated render targets would also be bound.
use super::effect::{Tokens, arguments, inside, lex};
use super::*;

struct SamplerHelper<'a> {
    declaration: Tokens<'a>,
    slots: Vec<(usize, &'a str)>,
    arity: usize,
}
#[derive(Default)]
pub(super) struct Helpers<'a> {
    templates: HashMap<&'a str, Vec<SamplerHelper<'a>>>,
    names: HashMap<(String, Vec<String>), String>,
    pending: Vec<(String, String)>,
}
impl<'a> Helpers<'a> {
    pub(super) fn record(&mut self, f: Tokens<'a>) -> Result<bool> {
        let params = arguments(inside(f, "(", ")")?);
        let mut slots = Vec::new();
        for (index, p) in params.iter().enumerate() {
            if let [.., ty, id] = *p
                && ["sampler", "sampler2D", "sampler3D", "samplerCUBE"]
                    .iter()
                    .any(|kind| ty.eq_ignore_ascii_case(kind))
            {
                slots.push((index, *id));
            }
        }
        if slots.is_empty() {
            return Ok(false);
        }
        self.templates.entry(f[1]).or_default().push(SamplerHelper {
            declaration: f,
            slots,
            arity: params.len(),
        });
        Ok(true)
    }

    pub(super) fn specialize(mut self, unspecialized: &str) -> Result<String> {
        if self.templates.is_empty() {
            return Ok(unspecialized.to_string());
        }
        let body = self.calls(&lex(unspecialized))?;
        let mut emitted = String::new();
        while let Some((head, template)) = self.pending.pop() {
            let code = self.calls(&lex(&template))?;
            emitted += &format!("{head} {{ {code} }}\n");
        }
        emitted.push_str(&body);
        Ok(emitted)
    }

    fn calls(&mut self, input: Tokens) -> Result<String> {
        enum Part<'b> {
            Words(Tokens<'b>),
            Literal(&'static str),
        }
        let mut out = String::new();
        let mut pending = vec![Part::Words(input)];
        while let Some(part) = pending.pop() {
            let mut words = match part {
                Part::Words(w) => w,
                Part::Literal(s) => {
                    out.push_str(s);
                    continue;
                }
            };
            while let Some((&name, rest)) = words.split_first() {
                words = rest;
                if words.first() != Some(&"(") || !self.templates.contains_key(name) {
                    out.push_str(name);
                    out.push(' ');
                    continue;
                }
                let params = inside(words, "(", ")")?;
                let args = arguments(params);
                let matching = self.templates[name]
                    .iter()
                    .find(|t| t.arity == args.len())
                    .with_context(|| format!("{name} の引数の数を確認してください"))?;
                let f = matching.declaration;
                let slots = matching.slots.clone();
                let mut bound = Vec::new();
                for &(i, _) in &slots {
                    let [arg] = args[i] else {
                        bail!("{name} のサンプラーは変数名で指定してください")
                    };
                    bound.push(arg.to_string());
                }
                let key = (name.to_owned(), bound);
                let label = if let Some(done) = self.names.get(&key) {
                    done.clone()
                } else {
                    let id = format!("mmeFn_{}_{}", self.names.len(), name);
                    let args = arguments(inside(f, "(", ")")?);
                    let sig = args
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !slots.iter().any(|s| s.0 == *i))
                        .map(|(_, p)| p.join(" "))
                        .collect::<Vec<_>>()
                        .join(" , ");
                    let body = inside(f, "{", "}")?
                        .iter()
                        .map(|&token| {
                            slots
                                .iter()
                                .position(|s| s.1 == token)
                                .map(|i| key.1[i].as_str())
                                .unwrap_or(token)
                        })
                        .collect::<Vec<_>>();
                    // Reserve the label before traversing the body. A recursive
                    // call resolves to that label and Slang can diagnose the cycle.
                    self.pending
                        .push((format!("{} {id} ( {sig} )", f[0]), body.join(" ")));
                    self.names.insert(key, id.clone());
                    id
                };
                out.push_str(&label);
                out.push_str(" ( ");
                pending.push(Part::Words(&words[params.len() + 2..]));
                pending.push(Part::Literal(" ) "));
                let mut sep = false;
                for (i, a) in args.iter().enumerate().rev() {
                    if !slots.iter().any(|s| s.0 == i) {
                        if sep {
                            pending.push(Part::Literal(", "));
                        }
                        pending.push(Part::Words(a));
                        sep = true;
                    }
                }
                break;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn two_distinct_sources_and_nested_sampler_helpers() {
        let mut h = Helpers::default();
        let helper =
            lex("float4 readTex ( float2 uv , sampler2D image ) { return tex2D ( image , uv ) ; }");
        let pair = lex(
            "float4 pair ( sampler a , sampler b , float2 uv ) { return readTex ( uv , a ) + readTex ( uv , b ) ; }",
        );
        assert!(h.record(&helper).unwrap());
        assert!(h.record(&pair).unwrap());
        let s = h
            .specialize(
                "return pair ( first , second , float2 ( 0 , 0 ) ) + readTex ( uv , first ) ;",
            )
            .unwrap();
        assert_eq!(s.matches("tex2D ( first ,").count(), 1);
        assert_eq!(s.matches("tex2D ( second ,").count(), 1);
        assert_eq!(s.matches("float4 mmeFn_").count(), 3);
        assert!(!s.contains("sampler"));
    }
}
