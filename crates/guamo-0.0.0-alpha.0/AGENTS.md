# `guamo` — API header

Header-file-style reference for the `guamo` crate: every public item with its signature,
contract and gotchas, so the crate can be used without reading its source. It ships inside the
package and is self-contained. Development documentation lives with the source at
<https://github.com/Boriken-Dev/guamo>.

| Feature | Adds | Default |
| --- | --- | --- |
| `std` | `Uri::from_path` and `Uri::to_path`, by the rules of the system the crate is built for | yes |
| `guatiao` | the module `schema`: a dialect whose options a guatiao schema declares, and the typed value they say; adds `guatiao` and `guatiao-intake`, turns `std` on, needs Rust 1.89 | no |

MSRV 1.85, edition 2024. No dependency by default. Without `std` the crate is `no_std` and needs `alloc`;
everything but `from_path` and `to_path` is there, the Windows and Unix conversions included, so
one system's rules can be used and tested on another. The crate holds no `unsafe`
(`#![forbid(unsafe_code)]`), no `static`, does no I/O and logs nothing.

The root re-exports `ConnectionString`, `Uri`, `Dialect`, `Resolver`, `Standard`, `Error`,
`Problem`, `ComponentError`, `LocalError` and `scheme_of`. The modules `connection`
(`Builder`, `Host`, `Pair`, `Saved`, `Taken`, `Place`, `HIDDEN`), `dialect` (the trait and its
answers) and `uri` (`Component`) are public.

Two types read addresses over one splitting layer: `ConnectionString` for what a program
connects to, read by the rules of its kind (a `Dialect`), and `Uri` for a file or a folder,
which every caller reads alike. Both keep the text as given and decode in their accessors.

## Schemes

```rust
pub fn scheme_of(text: &str) -> Option<&str>;   // as written
```

A scheme is `[a-z][a-z0-9+.-]*`, 2 to 32 characters, followed by `:`, compared without case.
One letter is a Windows drive: `C:\x` and `D:/x` have no scheme, nor has `/home/x`.

## Connection strings (`guamo::connection`)

```rust
pub struct ConnectionString;   // Clone, Eq, Hash, FromStr (Standard); Display and Debug hide secrets
impl ConnectionString {
    pub fn parse(text: &str, dialect: &dyn Dialect) -> Result<Self, Error>;
    pub fn parse_with(text: &str, resolver: &(impl Resolver + ?Sized)) -> Result<Self, Error>;
    pub fn builder(scheme: &str) -> Builder;
    pub fn restore(text: &str, taken: &[Taken], dialect: &dyn Dialect) -> Result<Self, Error>;

    pub fn scheme(&self) -> &str;                       // as written; compare without case
    pub fn rest(&self) -> &str;                         // after `scheme:`, password included
    pub fn is_opaque(&self) -> bool;                    // the dialect owns the rest
    pub fn has_authority(&self) -> bool;                // `scheme://…`, even empty
    pub fn user(&self) -> Option<Cow<'_, str>>;         // decoded; None with no `@`
    pub fn password(&self) -> Option<Cow<'_, str>>;     // decoded; None with no `:` in the user information
    pub fn hosts(&self) -> impl ExactSizeIterator<Item = Host<'_>> + '_;
    pub fn host(&self) -> Option<Host<'_>>;             // the first
    pub fn path(&self) -> Cow<'_, str>;                 // decoded; "" when none or opaque
    pub fn path_as_written(&self) -> &str;
    pub fn query(&self) -> Option<&str>;                // as written, no `?`
    pub fn options(&self) -> impl Iterator<Item = Pair<'_>> + '_;   // in order, repeats included
    pub fn option(&self, key: &str) -> Option<Cow<'_, str>>;        // written once; "" for a flag
    pub fn option_values(&self, key: &str) -> Vec<Cow<'_, str>>;
    pub fn fragment(&self) -> Option<Cow<'_, str>>;     // None with no `#`, Some("") for `#` alone
    pub fn as_str_with_secrets(&self) -> &str;          // the text as given; never log it

    pub fn shown(&self, vouched: impl Fn(&str) -> bool) -> String;
    pub fn saved(&self, vouched: impl Fn(&str) -> bool) -> Saved;
}

pub struct Host<'a>;   // Debug, Clone, Copy, Eq, Hash
impl<'a> Host<'a> {
    pub fn name(&self) -> Cow<'a, str>;     // decoded, no brackets, case kept: `%2frun%2fldapi` is `/run/ldapi`
    pub fn port(&self) -> Option<u16>;
    pub fn is_ip_literal(&self) -> bool;    // `[::1]`
    pub fn as_written(&self) -> &'a str;    // brackets and port included
}

pub struct Pair<'a>;   // Clone, Eq; Debug shows the value only when OptionKind::Plain
impl<'a> Pair<'a> {
    pub fn key(&self) -> &str;              // decoded, lower-cased under KeyCase::Lower
    pub fn value(&self) -> Option<&str>;    // decoded; None for a key with no `=`
    pub fn kind(&self) -> OptionKind;
    pub fn as_written(&self) -> &'a str;
}

pub struct Builder;    // Clone, Default; Debug hides the password, values and rest
impl Builder {
    pub fn new(scheme: &str) -> Self;
    pub fn user(self, user: &str) -> Self;
    pub fn password(self, password: &str) -> Self;
    pub fn host(self, name: &str, port: Option<u16>) -> Self;   // one more; a name with `:` goes in brackets
    pub fn empty_authority(self) -> Self;                       // `scheme://`, `scheme:///path`
    pub fn path(self, path: &str) -> Self;                      // `/` separates; gets a leading `/` with an authority
    pub fn option(self, key: &str, value: &str) -> Self;
    pub fn flag(self, key: &str) -> Self;                       // `key` with no `=`
    pub fn fragment(self, fragment: &str) -> Self;
    pub fn rest(self, rest: &str) -> Self;                      // as written; every other part left out
    pub fn build(&self, dialect: &dyn Dialect) -> Result<ConnectionString, Error>;
}

pub const HIDDEN: &str = "***";
pub struct Saved;      // Clone, Eq; Debug shows the text and the places, no value
impl Saved {
    pub fn text(&self) -> &str;
    pub fn taken(&self) -> &[Taken];
    pub fn into_parts(self) -> (String, Vec<Taken>);
}
pub struct Taken;      // Clone, Eq; Debug shows the place, never the value
impl Taken {
    pub fn new(place: Place, value: &str) -> Self;
    pub fn place(&self) -> &Place;
    pub fn value(&self) -> &str;   // decoded for a password or an option, as written for a rest value
}
pub enum Place { Password, Option(String), Rest(String) }   // non_exhaustive
```

**Reading.** The scheme comes first. If the dialect owns the rest (`owns_rest`), nothing after
`scheme:` is cut or decoded: `sqlite:/data/a#b.db` names that file. Otherwise, by RFC 3986, the
fragment is cut at the first `#`, the query at the first `?` before it, and the authority after
`//` up to the next `/`; the authority splits at its last `@` and the user information at its
first `:`. Every escape is checked: a `%` not followed by two hex digits, or a decoded part
that is not UTF-8, is refused (`Problem::Escape`, `Problem::Utf8`). Several hosts, `,`
separated, are read only where the dialect says so; an empty one among them is `NoHost`. A port
is digits up to 65535; an empty one (`host:`) is refused, and so is an IPv6 address with no
brackets (`vnc://::1`, `Problem::Bracket`). `parse_with` asks the resolver for the
scheme's dialect, lower-cased; no scheme and an unknown one name the schemes it knows.

**Building.** `Builder::build` writes the text, encoding each part, and parses it with the same
dialect, so parts and text follow one rule and the result reads back the parts given.

**Showing.** `Display` (and `Debug`, as `ConnectionString("…")`) is `shown(|_| false)`. Behind
`HIDDEN` go: the password; an option the dialect declares `Secret`; an option whose decoded key
is `password` in any letter case, whatever the dialect says; a value the dialect finds in a rest
it owns (`hidden_in_rest`); and every `Undeclared` option unless `vouched` answers `true` for
its key (as `Pair::key` reads it). A `Plain` option is shown, and so are the user, the hosts, the
path, the keys and the fragment. Text with `HIDDEN` where a
password, an option value or a hidden rest value would be is refused (`Problem::Marker`): a
shown string is never read back as the real one.

**Saving.** `saved` takes out what `shown` hides and returns the text without it plus each value
by its place: the password is cut (the user stays; with no user the user information goes), a
hidden option is dropped with its key (the others keep their order; a query left empty loses its
`?`), a rest value is emptied with its key kept. The saved text holds no marker and parses.
`restore` puts the password back into the user information, each option at the end of the
query and each rest value where the dialect finds its key; a password where there is no
authority, or a rest key the dialect does not find, is `NoPlace`.

Equality and hashing compare the scheme without case and the rest as written.

## Dialects (`guamo::dialect`)

```rust
pub trait Dialect {
    fn owns_rest(&self, rest: &str) -> bool { false }
    fn host(&self) -> HostRule { HostRule::Required }
    fn several_hosts(&self) -> bool { false }
    fn key_case(&self) -> KeyCase { KeyCase::AsWritten }
    fn plus_is_space(&self) -> bool { false }
    fn repeated(&self) -> Repeated { Repeated::List }
    fn option(&self, key: &str) -> OptionKind { OptionKind::Undeclared }
    fn undeclared(&self) -> Undeclared { Undeclared::Pass }
    fn hidden_in_rest(&self, rest: &str) -> Vec<RestValue> { vec![] }
}
pub struct Standard;                                   // overrides nothing
pub enum HostRule { Required, UnlessPath, Optional }   // all five enums non_exhaustive
pub enum KeyCase { AsWritten, Lower }
pub enum Repeated { List, Refuse }
pub enum OptionKind { Undeclared, Plain, Secret }
pub enum Undeclared { Pass, Refuse }
pub struct RestValue;
impl RestValue {
    pub fn new(key: impl Into<String>, range: Range<usize>) -> Self;   // byte offsets in the rest
    pub fn key(&self) -> &str;
    pub fn range(&self) -> Range<usize>;
}
pub trait Resolver {
    fn dialect(&self, scheme: &str) -> Option<&dyn Dialect>;   // scheme given lower-case
    fn schemes(&self) -> Vec<String>;
}
impl Resolver for [(&str, &dyn Dialect)];   // a table; scheme matched without case
```

A dialect overrides only where its kind differs from the standard shape. `owns_rest` is asked
with the text after `scheme:`, so one scheme can own its rest in one spelling and not another
(libpq's `postgres:host=db1 dbname=app` and `postgres://db1/app`). `HostRule::Required` refuses
`scheme://`, `scheme:///path` and `scheme:path`; `UnlessPath` allows the empty host when a path
follows (`serial:///COM3`); `Optional` allows none (`shell://`, `unix:/run/a.sock`). `option`
is asked with the key as `key_case` reads it. A dialect is asked while parsing and its answers
are kept: the string does not hold the dialect.

## Options by a schema (`guamo::schema`, feature `guatiao`)

```rust
pub struct SchemaDialect<'a, D = Standard>;   // Clone, Copy; Debug shows the base only
impl<'a> SchemaDialect<'a> { pub fn new(schema: SchemaRef<'a>) -> Self; }          // over Standard
impl<'a, D: Dialect> SchemaDialect<'a, D> { pub fn over(schema: SchemaRef<'a>, base: D) -> Self; }
impl<D: Dialect> Dialect for SchemaDialect<'_, D>;

pub fn read<'p>(options: impl IntoIterator<Item = Pair<'p>>, schema: SchemaRef<'_>)
    -> Result<Value, OptionError>;
pub fn read_in<'p>(options: impl IntoIterator<Item = Pair<'p>>, schema: SchemaRef<'_>, alloc: Alloc)
    -> Result<Value, OptionError>;             // Alloc::wiping() for options that hold a secret

pub enum OptionError {                         // non_exhaustive; Clone, PartialEq, core::error::Error
    Repeated { key: String },
    Refused(guatiao::schema::ValidationError), // names the option, the keyword and its limit
    Memory,
}
```

`SchemaRef`, `Value`, `Alloc` and `ValidationError` are guatiao's: a program using them needs the
same guatiao. **The dialect** answers `option` by the schema: `Secret` for a field marked
`x-sensitive` or `writeOnly`, or under one that is, `Plain` for any other it declares. What the
schema does not declare, and everything else, is the base's answer: a program's own options
(a pin it keeps in the address) are declared there.

**`read`** gives a map of the options that are written, each typed and within its limits. A key
with no `=` is `true`. A list is an option written once for each item, in order, or by position
(`tag[0]=a`); `tag=[]` is the empty one; anything else written twice is `Repeated`. A nested field is written by its path in guatiao-intake's grammar
(`tls.ca=…`, `env[PATH]=…`, `auth=userpass&auth.username=…`); bytes are base64. An undeclared option is refused
with the ones there are: filter out the program's own first
(`whole.options().filter(|pair| …)`). A field left out is left out of the value, its default and
`required` not looked at: the host and the caller's own settings are put in after, and the whole is
judged by `guatiao::schema::validate` or by the provider it is given to. An error names the
option and never the text it was given.

## Path addresses (`guamo::uri`)

```rust
pub struct Uri;    // Clone, Eq, Hash, Display, Debug, FromStr
impl Uri {
    pub fn parse(text: &str) -> Result<Self, Error>;
    pub fn archive(scheme: &str, inner: &Self) -> Result<Self, Error>;   // `zip:file:///a.zip!/`

    pub fn scheme(&self) -> &str;
    pub fn authority(&self) -> Option<&str>;        // as written; None with no `//`
    pub fn host(&self) -> Option<&str>;             // as written, no brackets
    pub fn path(&self) -> &str;                     // as written
    pub fn components(&self) -> impl Iterator<Item = Component<'_>> + '_;
    pub fn name(&self) -> Option<Component<'_>>;    // the last component
    pub fn query(&self) -> Option<&str>;
    pub fn query_value(&self, key: &str) -> Option<&str>;   // the first `key=…`, as written
    pub fn without_query(&self) -> Self;            // and without the fragment
    pub fn fragment(&self) -> Option<&str>;
    pub fn inner(&self) -> Option<Self>;            // the archive an address is in
    pub fn as_str(&self) -> &str;

    pub fn child(&self, name: &str) -> Result<Self, Error>;
    pub fn join(&self, relative: &str) -> Result<Self, Error>;
    pub fn parent(&self) -> Option<Self>;
    pub fn is_under(&self, base: &Self) -> bool;
    pub fn relative_to(&self, base: &Self) -> Option<String>;

    pub fn from_unix_path(path: &[u8]) -> Result<Self, Error>;
    pub fn to_unix_path(&self) -> Result<Vec<u8>, Error>;
    pub fn from_windows_path(path: &str) -> Result<Self, Error>;
    pub fn to_windows_path(&self) -> Result<String, Error>;
    pub fn from_path(path: &Path) -> Result<Self, Error>;     // std
    pub fn to_path(&self) -> Result<PathBuf, Error>;          // std
}
pub struct Component<'a>;   // Debug, Clone, Copy, Eq, Hash
impl<'a> Component<'a> {
    pub fn as_str(&self) -> &'a str;                  // as written
    pub fn decode(&self) -> Cow<'a, [u8]>;            // bytes: a Unix name need not be UTF-8
    pub fn decode_utf8(&self) -> Option<Cow<'a, str>>;
}
```

`parse` takes any scheme, known or not. A password in the user information is refused
(`Error::Password`, whose message shows neither the user nor the query), in an archive's inner
address too; malformed escapes in the path or authority and a malformed port are `Error::At`.
A local path has no scheme and is `NoScheme`: use `from_path`.

**Archives.** `zip:<address>!/<member>` names a member: the last `!/` splits, the inner address
is kept whole, and the components are the member's. `inner` also splits an address with an
authority there (`git+https://h/r.git!/folder` is in `git+https://h/r.git`), whose components are
its whole path. In a `file:` address, and before anything that is no address, `!` is part of a
name: `file:///home/Yahoo!/a` is a file in a folder. `child` and `from_path` code a `!`.

**Components.** Below the root, or below an archive's `!/`. A final `/` adds no empty
component; `a//b` has one between. `child` adds one component, percent-coded, before the query
(the query and the fragment are kept): `a:b`, `?` and `#` stay in the name, never resolved as an
RFC 3986 reference. An empty name, `.`, `..`, a `/` or `\`, NUL or another control character is
`Error::Component`. `join` adds each `/`-separated piece by `child` and keeps a final `/`.
`parent` drops the last component and keeps the query and the fragment; `None` at a root.

**Containment.** `is_under` compares the scheme and the host without case and the rest of the
authority, and of any archive's inner address, as written. Components are compared decoded and
whole: `/a/bc` is not below `/a/b`, `%61` is `a`, and an encoded `/` stays inside its component
(`api/org%2Frepo` is below `api/`). Each decoded component of the candidate is also split at `/`
and `\` to look for `..`, and any `..` part means "not below", as does a control character, raw
or encoded, anywhere (`.%09.` is `..` to a reader that drops tabs). The query and the fragment
are not compared. `relative_to` gives the components below `base`, as written, joined by `/`.

**Local paths.** `from_windows_path` reads `C:\a b\x` as `file:///C:/a%20b/x`,
`\\server\share\x` as `file://server/share/x`, and reads through `\\?\` and `\\?\UNC\`; `/` and
`\` both separate, and `#`, `?` and `%` in a name are coded. A path with no drive and root or UNC
host (`x\y`, `\x`, `C:x`, `C:`), or of a device (`\\.\pipe\x`), is `NotAbsolute`. `to_windows_path`
gives `C:\…` for a drive and `\\host\share\…` for another host. `from_unix_path` takes bytes and codes a
name that is not UTF-8, which `to_unix_path` gives back whole; Unix has no UNC path, so any host
but `localhost` is `OtherHost`; so is `.` or `?` as a host on Windows, which would name a device.
An address with no path (`file://`) is `NotAbsolute` on Unix. Both directions ignore the query and the fragment; a component
that decodes to a separator is `EncodedSeparator`, a NUL is `Nul`. `from_path` and `to_path` use
the Windows rules on Windows and the Unix rules elsewhere. A permission check uses `to_path` (or
the explicit function) and checks the very path it returns, which is the path then opened.

Equality and hashing compare the scheme and host without case and the rest as written.

## Errors

```rust
pub enum Error {                     // non_exhaustive; Clone, Eq; core::error::Error
    NoScheme { known: Vec<String> },       // known: empty when no resolver was asked
    UnknownScheme { known: Vec<String> },
    NoHost,
    At { at: usize, problem: Problem },    // byte offset in the text
    Password,
    NoPlace,
    Component(ComponentError),
    Local(LocalError),
}
pub enum Problem { Port, Bracket, Escape, Utf8, Undeclared, Repeated, Marker }
pub enum ComponentError { Empty, Dot, Separator, Control }
pub enum LocalError { NotFile, OtherHost, NotAbsolute, NoDrive, EncodedSeparator, Nul, NotUnicode }
// all non_exhaustive; From<ComponentError> and From<LocalError> for Error
```

No error carries or prints any of the text it refused: a message names the problem and, for
`At`, the offset; `UnknownScheme` does not repeat the scheme. A caller that wants to show where
an address is wrong slices its own copy at `at`, and should show it with `shown`.

## Gotchas

- `as_str_with_secrets` and `Saved::taken` are the only ways a secret leaves a
  `ConnectionString`. Everything else that prints hides.
- `option` answers `None` for a key written twice; read it with `option_values`.
- `saved(vouched)` keeps a vouched-for undeclared value in the text, exactly as `shown` shows
  it; vouch only for what may be written to disk.
- A `ConnectionString` compares by text: two spellings of one address are different values.
- `HostRule::Required` is the default: a dialect for a hostless kind must say so.
- `Uri::query_value` is not decoded; `ConnectionString::option` is.
- `to_windows_path` refuses a host with a separator, NUL or a name that is not UTF-8; a check on
  the string before conversion is no check on the path.
