import Foundation

/// A motor (Rust) angol hibaüzenetei a felület nyelvén. Csak az ismert, felhasználónak szóló
/// üzeneteket fordítja (crates/quince-auth/src/lib.rs `#[error]` szövegei); minden más
/// változatlanul jelenik meg.
enum EngineMessages {
    private static let fixed: [String: String] = [
        "Apple didn't accept that Apple Account or password. Use your Apple Account password itself: an app-specific password can't sign in here.": "mac.engine.badPassword",
        "Apple has locked this Apple Account for security. Unlock it at iforgot.apple.com, then sign in here again.": "mac.engine.locked",
        "That code didn't match. Check your iPhone and try again.": "mac.engine.wrongCode",
        "Apple needs one more step on your Apple Account first. Sign in at account.apple.com, finish what it asks, then sign in here again.": "mac.engine.oneMoreStep",
        "Apple’s servers are busy right now. Try again in a few minutes.": "mac.engine.busy",
        "Apple asked to wait before signing in again. Try again in a few minutes: trying again right away can make Apple lock the account for a while.": "mac.engine.rateLimited",
        "Apple keeps this Apple Account on your region's iCloud servers. Sign in again to continue there.": "mac.engine.regionServers",
        "Apple keeps this Apple Account on your region's iCloud servers, and has sent a new code for them. Enter the new code.": "mac.engine.regionNewCode",
        // A mentés és az export (crates/quince-backup).
        "That folder holds Skykeep’s own data. Choose another one.": "mac.engine.folderOwnData",
        "That folder is in iCloud: everything put there would upload again. Choose one on this computer.": "mac.engine.folderInICloud",
        "That’s a system folder. Choose one in your home folder or on a drive.": "mac.engine.folderSystem",
        "That folder isn’t there any more.": "mac.engine.folderGone",
        "Choose a folder to export into.": "mac.engine.folderChoose",
        "An export is already under way.": "mac.engine.exportBusy",
        "A download arrived incomplete. It's tried again shortly.": "mac.engine.backupIncomplete",
        "A mirror can't be the backup folder, inside it, or hold it. Choose another folder.": "mac.engine.mirrorOverlap",
        "Two mirrors can't share a folder. Choose another folder.": "mac.engine.mirrorShared",
        "Choose a folder for the mirror.": "mac.engine.mirrorChoose",
        "Backup is off.": "mac.engine.backupOff",
        // A kijelöltek letöltése (crates/quince-backup/src/download.rs).
        "The folder to save into isn’t there.": "mac.engine.dlFolderGone",
        "A download is already running.": "mac.engine.dlBusy",
        "Those items are no longer in iCloud Drive.": "mac.engine.dlDriveGone",
        "That place isn\u{2019}t in the mirror list any more.": "mac.engine.upPlaceGone",
        "The mirrors are being copied to now. Try again when that is done.": "mac.engine.cleanBusy",
        "A mirror is already being tidied.": "mac.engine.cleanRunning",
        "Look at the mirror first.": "mac.engine.cleanLookFirst",
        "Choose the backup folder first.": "mac.engine.cleanNoMain",
        "The backup folder holds no photos: nothing is tidied.": "mac.engine.cleanNoPhotos",
        "Name a folder to put the files in.": "mac.engine.upFolderName",
        "Google Drive's sign-in has ended (revoked, unused for six months, or a project left in Testing). Sign in to Google Drive again.": "mac.engine.gdEnded",
        "Sign in to Google Drive again.": "mac.engine.gdAgain",
        "Google Drive's sign-in has ended. Sign in to Google Drive again.": "mac.engine.gdAgain",
        "Google Drive is full.": "mac.engine.gdFull",
        "Google Drive's sign-in isn't in the keychain. Sign in to Google Drive again.": "mac.engine.gdNotInKeychain",
        "Google's sign-in wasn't finished in five minutes. Try again.": "mac.engine.gdTimeout",
        "Google gave no lasting access. Try signing in again.": "mac.engine.gdNoLasting",
        "Google's answer didn't match this sign-in. Try again.": "mac.engine.gdMismatch",
        "Start Google Drive's sign-in first.": "mac.engine.gdStartFirst",
        "The WebDAV server didn't accept the user name or password.": "mac.engine.davAuth",
        "The WebDAV server is full.": "mac.engine.davFull",
        "The WebDAV server doesn't let this user write to the folder: give the user read and write permission on it.": "mac.engine.davNoWrite",
        "That isn't a WebDAV address: it starts with https://.": "mac.engine.davNotUrl",
        "Only an https:// WebDAV address is used: http would send the password unencrypted.": "mac.engine.davHttpsOnly",
        "The WebDAV password isn't in the keychain. Add the place again.": "mac.engine.davNoPassword",
        "The WebDAV server took the probe file but didn't list it. Check the folder's address.": "mac.engine.davProbeUnlisted",
        "The probe file couldn't be read back.": "mac.engine.davProbeUnread",
    ]

    /// Mintára illeszkedő üzenetek: (minta, kulcs, a csoport helyőrzőjének neve).
    private static let patterns: [(String, String, String)] = [
        (#"The backup folder isn't there: (.+)\. Connect its drive and it carries on\."#, "mac.engine.backupFolderMissing", "folder"),
        (#"The backup drive is full\. Free up space on it, or choose another folder\. \((.+)\)"#, "mac.engine.backupFull", "folder"),
        (#"Skykeep can't write to the backup folder: (.+)\. Choose another folder\."#, "mac.engine.backupNoWrite", "folder"),
        (#"The backup folder couldn't be written: (.+)"#, "mac.engine.backupWriteFailed", "reason"),
        (#"The WebDAV server isn't answering: (.+)"#, "mac.engine.davUnreachable", "reason"),
        (#"The WebDAV server refused: (.+)"#, "mac.engine.davRefused", "reason"),
        (#"The WebDAV folder isn't there: (.+)\. Make it on the server first\."#, "mac.engine.davNoFolder", "folder"),
        (#"That isn't an IP address: (.+)"#, "mac.engine.notIp", "reason"),
        (#"Google refused the sign-in: (.+)"#, "mac.engine.gdRefusedSignIn", "reason"),
        (#"Google's sign-in was not given: (.+)"#, "mac.engine.gdNotGiven", "reason"),
        (#"Google Drive refused: (.+)"#, "mac.engine.gdRefused", "reason"),
        (#"Google Drive isn't answering \((.+)\)\."#, "mac.engine.gdUnreachable", "reason"),
        (#"The mirror isn't there: (.+)\. Connect it and it carries on\."#, "mac.engine.mirrorMissing", "folder"),
        (#"The mirror couldn't be written: (.+)"#, "mac.engine.mirrorNoWrite", "folder"),
        (#"The files couldn't be put there: (.+)"#, "mac.engine.upNoWrite", "folder"),
        (#"The backup folder isn't there: (.+)\. Connect its drive and try again\."#, "mac.engine.cleanMainAway", "folder"),
        (#"The mirror's files couldn't be set aside: (.+)"#, "mac.engine.cleanFailed", "folder"),
    ]

    private static let reasons: [String: String] = [
        "it took too long to answer": "mac.engine.tookTooLong",
        "check your connection": "mac.engine.checkConnection",
        "the connection dropped": "mac.engine.connectionDropped",
    ]

    static func localized(_ reason: String) -> String {
        if let key = fixed[reason] {
            return L(key)
        }
        if let seconds = capture(reason, #"Too many attempts\. Try again in (\d+) seconds\."#) {
            return L("mac.engine.tooManyAttempts", ["seconds": seconds])
        }
        if let why = capture(reason, #"couldn't reach Apple: (.+)"#) {
            return L("mac.engine.unreachable", ["why": reasons[why].map { L($0) } ?? why])
        }
        if let regex = try? Regex(#"(\d+) of the (\d+) photos on the mirror aren't in the backup folder: .+"#),
           let m = try? regex.wholeMatch(in: reason), m.count > 2,
           let count = m[1].substring, let total = m[2].substring {
            return L("mac.engine.cleanTooMany", ["count": String(count), "total": String(total)])
        }
        for (pattern, key, name) in patterns {
            if let part = capture(reason, pattern) { return L(key, [name: part]) }
        }
        return reason
    }

    /// Az első zárójeles csoport, ha az egész szöveg illeszkedik a mintára.
    private static func capture(_ text: String, _ pattern: String) -> String? {
        guard let regex = try? Regex(pattern),
              let match = try? regex.wholeMatch(in: text),
              match.count > 1,
              let part = match[1].substring
        else { return nil }
        return String(part)
    }
}
