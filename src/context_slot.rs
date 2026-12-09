use vstd::prelude::*;

verus! {

/// Runs one chunk with the local context owner. Only a successful operation
/// can return an owner to the slot.
pub(crate) fn run_chunk<Context, Error>(
    slot: &mut Option<Context>,
    unavailable: Error,
    operation: impl FnOnce(Context) -> Result<Context, Error>,
) -> (result: Result<(), Error>)
    requires
        match *old(slot) {
            Some(context) => call_requires(operation, (context,)),
            None => true,
        },
    ensures
        result is Err ==> *final(slot) is None,
        result is Ok ==> *final(slot) is Some,
        *old(slot) is None ==> result == Err(unavailable),
        match (*old(slot), *final(slot)) {
            (Some(previous), Some(next)) => {
                call_ensures(operation, (previous,), Ok::<Context, Error>(next))
            }
            (_, None) => true,
            (None, Some(_)) => false,
        },
{
    let context = match slot.take() {
        Some(context) => context,
        None => return Err(unavailable),
    };
    match operation(context) {
        Ok(context) => {
            *slot = Some(context);
            Ok(())
        }
        Err(error) => Err(error),
    }
}

}
