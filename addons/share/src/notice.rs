//! Every warning the user sees, in one place. SECURITY.md says the same
//! things at more length, so change both together.

/// Shown on first run. Each one has its own checkbox.
pub const AGREE: &[(&str, &str)] = &[
    (
        "This add-on connects my PC to other computers.",
        "Only connect to people you know and trust. A friend you connect to can see your IP address, \
         your sharing name, and every clip on your share list.",
    ),
    (
        "I will check what is in a clip before I share it.",
        "Clips can show chats, notifications, e-mail addresses, passwords, tokens, your real name, \
         your location, or typed keys (Key overlay). They can record other people's voices. Once \
         someone has a copy you cannot take it back. Share only what you have the right to share.",
    ),
    (
        "Files from other people can be dangerous.",
        "Clips and pictures are checked by their first bytes, but this is not a virus scan. A \
         specially made video could attack a bug in a video player. If a vault owner allows other \
         kinds of file, they are only saved to this PC and never opened by this add-on, but \
         opening one yourself can run code. Accept files only from people you trust, and keep \
         Windows and SimpleClip up to date.",
    ),
    (
        "I use this at my own risk.",
        "This is free software with no warranty (MIT licence). It has not had an independent \
         security audit. The authors are not responsible for lost or leaked data, for what other \
         people send or do with your clips, or for breaking your network's or provider's rules.",
    ),
];

pub const OPEN_PORT: &str =
    "SimpleClip will listen on a port so a friend can connect to this PC.\n\n\
• While it is open, anyone who can reach your address can knock. Nobody gets in until you say yes \
(or you chose to always allow them).\n\
• Your invite code contains your IP addresses and your public sharing key. Send it privately.\n\
• Windows Firewall may ask whether to allow sc-share (Clip sharing). Allow it on private networks only, \
unless you know why you need more. Allowing it can need an administrator.\n\
• It stays open while you use other parts of SimpleClip. It closes when you press Turn off, when you \
quit this window or SimpleClip, or after a while with nobody connected (2 hours unless you change it in Setup).";

pub const TUNNEL: &str = "Your friend reaches you through Cloudflare. The connection stays end-to-end encrypted, so \
Cloudflare can't read what you send, but it sees that you're connected, when, how much, and both IP \
addresses. Cloudflare's terms apply. Anyone who learns the tunnel's address can knock; nobody gets in \
until you say yes. Quick tunnels have no uptime promise. The tunnel ends when you turn sharing off or \
close SimpleClip.";

pub const GET_CLOUDFLARED: &str = "This downloads Cloudflare's own program, cloudflared (about 60 MB), once, from its official \
GitHub release, and checks it against the checksum GitHub publishes. It is kept in this add-on's data \
folder and removed with the add-on.";

pub const ROUTER: &str = "This asks your router (UPnP) to forward the port from the internet to this PC. \
Anyone on the internet will be able to knock while it is open, and port scanners will find it. Leave it \
off if your friend is on your home network or on a VPN such as Tailscale or Nebula. Your invite code will \
then include your public IP address, which shows roughly where you are. We remove the rule when you close \
the port. If the app crashes, most routers drop it within 2 hours, but some keep it until you delete it \
in the router's settings.";

pub const TYPED_ADDRESS: &str = "You are connecting by address, so SimpleClip cannot know who is on the \
other end. After they let you in, compare the safety code with them over a call or chat you already \
trust. Nothing is shared until you confirm it.";

pub const REQUEST: &str = "Say yes only if you are expecting this person right now. Anyone can pick any \
name. Ask them to read you the safety code and check it is the same. If it is not, say no: someone may \
be listening in between.";

pub const ALWAYS: &str = "\"Always allow\" lets this exact computer in again without asking.";

pub const COMPARE: &str =
    "Compare this code with your friend over a call or chat you already trust. \
Nothing is shared in either direction until you confirm.";

pub const ON_VAULT: &str =
    "While you share, other people with a key to your vault see that you are, and get your invite code, \
which holds your network address (or tunnel address). You still approve anyone not on your Always allow list.";

pub const PUBLIC_NETWORK: &str =
    "Windows counts this network as Public. Anyone on it can try to reach you while you share. In a cafe, hotel or \
school, use a Cloudflare tunnel. At home, set the network to Private in Windows settings and, in Windows Security \
under Allow an app through firewall, untick Public for sc-share.";

pub const SHARE_LIST: &str =
    "Every friend connected to you can see and download everything on this \
list, with each clip's preview, bookmarks and description. It is empty again the next time you start.";

pub const OFFER: &str =
    "The file will be saved on your PC. Accept only if you trust the sender and \
were expecting it.";

pub const VAULT_JOIN: &str = "Before you add a vault:\n\n\
• Whoever runs the server can see, copy, change and delete everything in it, including \"My folder\". \
\"My folder\" only hides your clips from other members. It is not end-to-end encrypted.\n\
• Everything in \"Shared\" can be downloaded by everyone who has a key to the vault.\n\
• If the vault is reached through a service such as Cloudflare, that service can see the traffic.\n\
• A vault is not a backup. Keep your own copy of anything you care about.\n\
• Your vault key works like a password. Don't post it. If it leaks, ask the owner for a new one.";

pub const VAULT_HTTP: &str =
    "This vault uses plain HTTP. That is acceptable only on a network you \
trust: other devices on it could read your key and your clips as they travel.";

pub const UPLOAD_SHARED: &str =
    "Everyone with a key to this vault will be able to see and download \
these. The server owner can see them too. Their bookmarks and descriptions go with them. Copies people download stay \
with them even if you delete the clip here.";

pub const UPLOAD_MINE: &str =
    "Other members can't see \"My folder\", but whoever runs the server can. \
It is not end-to-end encrypted.";

pub const PRIVACY: &str = "What this add-on stores, only on this PC: your sharing name, your sharing key \
and vault key (both encrypted for your Windows account), the friends you have connected with and where to find them, those you always allow or blocked, and a \
few settings. There is no account, no analytics and no server of ours. It talks only to the friends you \
connect to, your router if you ask it to, and the vault you add. Malware or another person using your \
Windows account could still read or use these.";

pub const REMOVE: &str = "To remove it completely: go to SimpleClip > Settings > \
Add-ons and press Remove on Clip sharing (on older versions, close the sharing window first). That deletes the add-on and its data. Clips you received stay \
in your clips folder. SimpleClip itself is unchanged. If Windows Firewall added a rule, you can delete \
it in Windows Security > Firewall > Allow an app.";
