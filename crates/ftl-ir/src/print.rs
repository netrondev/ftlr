use crate::{Block, Function, Value};
use std::fmt;

impl fmt::Display for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "fn {:?} -> {:?}", self.sig.params, self.sig.rets)?;
        for (b, insts) in self.blocks.iter().enumerate() {
            writeln!(f, "{:?}:", Block(b as u32))?;
            for &v in insts {
                let i = self.inst(v);
                match i.ty {
                    Some(t) => writeln!(f, "  {:?}: {t:?} = {:?}", Value(v.0), i.op)?,
                    None => writeln!(f, "  {:?}", i.op)?,
                }
            }
        }
        Ok(())
    }
}
