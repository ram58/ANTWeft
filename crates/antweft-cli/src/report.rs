//! Every message Antweft shows has one shape: what happened, where it happened, and what to
//! do next ("Developer experience and error surfacing").

use std::fmt;

/// A problem to show the user, in the what / where / next shape.
pub struct Report {
    pub what: String,
    pub location: String,
    pub next: String,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "error: {}", self.what)?;
        writeln!(f, "  where: {}", self.location)?;
        write!(f, "  next:  {}", self.next)
    }
}
