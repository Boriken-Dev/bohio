# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- `ConnectionString`: a connection string read by the rules of its kind, a `Dialect` given by
  the caller (`Standard` by default) or found by a `Resolver` from the scheme. A dialect says
  whether the rest after the scheme is its own, whether a host is needed, whether several are
  allowed, how keys are cased, whether `+` is a space, what a repeated key is, which options it
  declares plain or secret and whether undeclared ones pass. Several hosts, a builder from parts
  that gives what parsing its text gives, and strict escapes (malformed or not UTF-8 is refused).
- Showing and saving a connection string: `Display` and `Debug` hide the password, `password`
  however written, declared secrets and every undeclared option the caller does not vouch for,
  behind `HIDDEN`; `saved` returns the text without them and each value taken out by its place,
  and `restore` puts them back. A string with the marker where a secret would be does not parse,
  and no error shows any of the text it refused.
- `Uri`: an address of a file or a folder with any scheme. Children added by component
  (`child`, `join`), `parent`, `name`, decoded `components`, `is_under` and `relative_to` over
  decoded components that refuse every spelling of `..`, archive members (`zip:<address>!/…`),
  and `file:` to and from local paths: Windows drives, UNC and `\\?\` paths, and Unix paths as
  bytes, each system's rules usable on the other.
- `scheme_of`: the scheme of a text, a one-letter one being a Windows drive.
- `no_std` with `alloc`; the `std` feature (default) adds `Uri::from_path` and `to_path`.

### Removed

- The feature `guatiao` and its module `schema`: the module is now the crate `guatiao-guamo`
  of [guatiao's repository](https://github.com/Boriken-Dev/guatiao). `guamo::schema::SchemaDialect`,
  `read`, `read_in` and `OptionError` are `guatiao_guamo::SchemaDialect`, `guatiao_guamo::read`,
  `guatiao_guamo::read_in` and `guatiao_guamo::OptionError`.
