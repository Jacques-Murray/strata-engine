use crate::entity::Entity;
use std::fmt;

/// Errors raised by [`World`](crate::World) operations, queries and system parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EcsError {
    /// A system (or query) asks for `&mut T` together with another `&T`/`&mut T` of the same
    /// type, which would alias. Rejected when the system is registered (FR-3.3).
    ConflictingAccess {
        /// The component or resource type requested twice.
        type_name: &'static str,
    },
    /// A system parameter needs a resource that has not been inserted.
    MissingResource {
        /// The missing resource type.
        type_name: &'static str,
    },
    /// A component column or resource is already borrowed incompatibly (for example, two live
    /// [`World::query`](crate::World::query) results that both write the same component).
    AlreadyBorrowed {
        /// The borrowed component or resource type.
        type_name: &'static str,
    },
    /// The entity handle is stale or was never allocated.
    NoSuchEntity(Entity),
}

impl fmt::Display for EcsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConflictingAccess { type_name } => {
                write!(f, "conflicting access to `{type_name}` (aliasing &mut)")
            }
            Self::MissingResource { type_name } => write!(f, "missing resource `{type_name}`"),
            Self::AlreadyBorrowed { type_name } => {
                write!(f, "`{type_name}` is already borrowed incompatibly")
            }
            Self::NoSuchEntity(entity) => write!(f, "no such entity: {entity}"),
        }
    }
}

impl std::error::Error for EcsError {}

/// An [`EcsError`] attributed to the system that caused it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemError {
    /// The system's name (its Rust type path).
    pub system: &'static str,
    /// What went wrong.
    pub error: EcsError,
}

impl fmt::Display for SystemError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "system `{}`: {}", self.system, self.error)
    }
}

impl std::error::Error for SystemError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}
