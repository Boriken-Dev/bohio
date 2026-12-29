// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The telnet, rfc2217 and serial-tcp providers as a library: put the file where `[providers] paths` names it.

bohio_api::guatiao::providers!(
    bohio_telnet::Telnet,
    bohio_telnet::Rfc2217,
    bohio_telnet::SerialTcp
);
