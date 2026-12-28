//! What a route is, and who says whether it can serve.

/// One of several ways to the same end: a gateway to a network, an account with a model, a server among equals. An application
/// implements it for its own type; [`Plain`] is one with nothing more.
pub trait Route {
    /// The name it is known by among the others: unique, and the key of what [`Memory`](crate::Memory) remembers of it.
    fn id(&self) -> &str;

    /// What it belongs to (a site, a provider, a harness). Whoever moves prefers the group they are in. Default none.
    fn group(&self) -> &str {
        ""
    }

    /// Higher goes first under [`Strategy::Priority`](crate::Strategy::Priority). A metric, where lower is better, is its negative.
    /// Default 0.
    fn priority(&self) -> i32 {
        0
    }

    /// Its share among equals under [`Strategy::RoundRobin`](crate::Strategy::RoundRobin). Default 1; 0 counts as 1.
    fn weight(&self) -> u32 {
        1
    }
}

impl<R: Route + ?Sized> Route for &R {
    fn id(&self) -> &str {
        (**self).id()
    }

    fn group(&self) -> &str {
        (**self).group()
    }

    fn priority(&self) -> i32 {
        (**self).priority()
    }

    fn weight(&self) -> u32 {
        (**self).weight()
    }
}

/// A route that carries the caller's own `payload` beside what a decision reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Plain<T = ()> {
    /// Its name.
    pub id: alloc::string::String,
    /// Its group.
    pub group: alloc::string::String,
    /// Its priority.
    pub priority: i32,
    /// Its weight.
    pub weight: u32,
    /// What taking it means to the caller.
    pub payload: T,
}

impl<T> Plain<T> {
    /// A route named `id`, of priority 0 and weight 1 in no group.
    #[must_use]
    pub fn new(id: impl Into<alloc::string::String>, payload: T) -> Self {
        Self {
            id: id.into(),
            group: alloc::string::String::new(),
            priority: 0,
            weight: 1,
            payload,
        }
    }

    /// Sets the group.
    #[must_use]
    pub fn group(mut self, group: impl Into<alloc::string::String>) -> Self {
        self.group = group.into();
        self
    }

    /// Sets the priority.
    #[must_use]
    pub const fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Sets the weight.
    #[must_use]
    pub const fn weight(mut self, weight: u32) -> Self {
        self.weight = weight;
        self
    }
}

impl<T> Route for Plain<T> {
    fn id(&self) -> &str {
        &self.id
    }

    fn group(&self) -> &str {
        &self.group
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn weight(&self) -> u32 {
        self.weight
    }
}

/// What is known of a route that can serve. The default is one that fits like any other, with nothing used and nothing running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Standing {
    /// How closely it fits the request; the closest go before every strategy. The length of the matching prefix for a network, 1
    /// for a model named exactly beside 0 for a pattern.
    pub closeness: u32,
    /// How much of what it can give is used, in thousandths; what is measured is the caller's own.
    pub used: u16,
    /// What runs on it now.
    pub active: u32,
    /// When it was last used, in Unix seconds, as somebody other than the [`Memory`](crate::Memory) says; the later counts.
    pub last_used: Option<i64>,
}

impl Standing {
    /// The default.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            closeness: 0,
            used: 0,
            active: 0,
            last_used: None,
        }
    }

    /// Sets how closely it fits.
    #[must_use]
    pub const fn closeness(mut self, closeness: u32) -> Self {
        self.closeness = closeness;
        self
    }

    /// Sets how much of it is used, in thousandths.
    #[must_use]
    pub const fn used(mut self, permille: u16) -> Self {
        self.used = permille;
        self
    }

    /// Sets what runs on it.
    #[must_use]
    pub const fn active(mut self, running: u32) -> Self {
        self.active = running;
        self
    }

    /// Sets when it was last used.
    #[must_use]
    pub const fn last_used(mut self, at: Option<i64>) -> Self {
        self.last_used = at;
        self
    }
}

/// Says of each route whether it can serve the request at hand, and how it stands. This is where a kind of routing has its own
/// rules: a network asks whether the destination is in the route's prefix and its gateway answers, a pool of models whether the
/// account has the model and an allowance left.
///
/// A closure `Fn(usize, &R) -> Result<Standing, Reason>` is one.
pub trait Judge<R> {
    /// Why a route cannot serve, in the caller's own terms.
    type Reason;

    /// How `route`, at position `at` of the table, stands.
    ///
    /// # Errors
    ///
    /// Why it cannot serve this request now.
    fn judge(&self, at: usize, route: &R) -> Result<Standing, Self::Reason>;
}

impl<R, N, F: Fn(usize, &R) -> Result<Standing, N>> Judge<R> for F {
    type Reason = N;

    fn judge(&self, at: usize, route: &R) -> Result<Standing, N> {
        self(at, route)
    }
}
