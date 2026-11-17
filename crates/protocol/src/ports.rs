use crate::{EpochMs, IdKind, PrimitiveError};

/// Injected time. Domain code never reads an ambient system clock (PLAN §1.6).
pub trait Clock: Send + Sync {
    fn now(&self) -> EpochMs;
}
/// Injected ID bodies. Implementations own uniqueness and supply 6–48 lowercase alphanumeric characters.
pub trait IdGen: Send + Sync {
    fn next_body(&self, kind: IdKind) -> String;
}
/// Typed operations available even on a `dyn IdGen`; invalid source output is rejected at the boundary.
pub trait IdGenExt: IdGen {
    fn next<I: crate::TypedId>(&self) -> Result<I, PrimitiveError> {
        I::from_body(&self.next_body(I::KIND))
    }
}
impl<T: IdGen + ?Sized> IdGenExt for T {}
