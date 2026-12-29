// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Proxmox providers as a library: put the file where `[providers] paths` names it.

bohio_api::guatiao::providers!(
    bohio_proxmox::Discovery,
    bohio_proxmox::Screen,
    bohio_proxmox::Serial,
    bohio_proxmox::Power
);
