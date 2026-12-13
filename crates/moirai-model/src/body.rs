//! Canonical body text at the typed write boundary ([F13 §3.7] I40′).

#[cfg(test)]
thread_local! {
    static I40P_WRITE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn i40p_write_calls() -> usize {
    I40P_WRITE_CALLS.get()
}

/// Normalises body text for a typed write ([F08 §5.3]).
// spec: [F13 §3.7] I40′
pub fn i40p_normalise_at_write(text: &str) -> String {
    #[cfg(test)]
    I40P_WRITE_CALLS.set(I40P_WRITE_CALLS.get() + 1);

    norm_text(text)
}

/// Normalises a text value: CR LF and lone CR become LF ([F08 §5.3]).
pub(crate) fn norm_text(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}
