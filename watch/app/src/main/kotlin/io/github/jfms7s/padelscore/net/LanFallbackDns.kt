package io.github.jfms7s.padelscore.net

import okhttp3.Dns
import java.net.Inet6Address
import java.net.InetAddress
import java.util.concurrent.ExecutionException
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

/**
 * Resolves the server's host so the watch reaches a LAN-only server on any network path.
 *
 * Over the phone's Bluetooth proxy the watch gets DNS servers that know only the public answer
 * (or don't answer at all), while the LAN addresses themselves are reachable. So for [host]: if the
 * system lookup returns a private address it is used as is; if it fails, hangs past [timeoutMillis]
 * or returns only public addresses, the configured [fallback] addresses go first (any public answer
 * is kept after them). TLS still verifies the certificate against the URL's host name, so this
 * changes where the watch connects, not whom it trusts. Every other host goes to [system] untouched.
 */
class LanFallbackDns(
    private val host: String,
    private val fallback: List<InetAddress>,
    private val system: Dns = Dns.SYSTEM,
    private val timeoutMillis: Long = 3_000,
    private val executor: ExecutorService = lookupExecutor,
) : Dns {
    override fun lookup(hostname: String): List<InetAddress> {
        if (!hostname.equals(host, ignoreCase = true) || fallback.isEmpty()) return system.lookup(hostname)
        val answer = try {
            // A blocking lookup can't be interrupted, so it runs on its own thread and is abandoned on timeout.
            executor.submit<List<InetAddress>> { system.lookup(hostname) }.get(timeoutMillis, TimeUnit.MILLISECONDS)
        } catch (_: TimeoutException) {
            emptyList()
        } catch (_: ExecutionException) {
            emptyList()
        } catch (_: InterruptedException) {
            // Not an IOException, so it would escape the callers' error handling; keep the flag and fall back.
            Thread.currentThread().interrupt()
            emptyList()
        }
        if (answer.any { it.isPrivate() }) return answer
        return fallback + answer.filterNot { it in fallback }
    }

    companion object {
        private val lookupExecutor: ExecutorService = Executors.newCachedThreadPool { runnable ->
            Thread(runnable, "padel-dns").apply { isDaemon = true }
        }
    }
}

/**
 * Parses one IPv4 dotted quad (0-255, no leading zeros) or IPv6 literal (no zone id), or returns
 * null. The bytes are built here and handed to [InetAddress.getByAddress], because `getByName` on
 * Android does a network lookup for anything it doesn't take for a literal (and reads `010` as octal).
 */
fun parseIpLiteral(text: String): InetAddress? {
    val bytes = parseIpv4(text) ?: parseIpv6(text) ?: return null
    return InetAddress.getByAddress(bytes)
}

private val ipv4Part = Regex("""0|[1-9]\d{0,2}""")

private fun parseIpv4(text: String): ByteArray? {
    val parts = text.split('.')
    if (parts.size != 4 || !parts.all { ipv4Part.matches(it) && it.toInt() <= 255 }) return null
    return ByteArray(4) { parts[it].toInt().toByte() }
}

private fun parseIpv6(text: String): ByteArray? {
    if (text.count { it == ':' } < 2) return null
    val gap = text.indexOf("::")
    val words = (if (gap < 0) fullIpv6Words(text) else gappedIpv6Words(text, gap)) ?: return null
    return ipv6Bytes(words)
}

/** The eight words of an IPv6 literal written out in full (no `::`). */
private fun fullIpv6Words(text: String): List<Int>? =
    ipv6Words(text, mayEndInIpv4 = true)?.takeIf { it.size == 8 }

/** The eight words of an IPv6 literal whose one `::` at [gap] stands for at least one zero word. */
private fun gappedIpv6Words(text: String, gap: Int): List<Int>? {
    if (text.indexOf("::", gap + 1) >= 0) return null
    val head = ipv6Words(text.substring(0, gap), mayEndInIpv4 = false) ?: return null
    val tail = ipv6Words(text.substring(gap + 2), mayEndInIpv4 = true) ?: return null
    val given = head.size + tail.size
    if (given > 7) return null
    return head + List(8 - given) { 0 } + tail
}

/** The 16-bit groups of one side of an IPv6 literal; a trailing dotted quad counts as two. */
private fun ipv6Words(part: String, mayEndInIpv4: Boolean): List<Int>? {
    if (part.isEmpty()) return emptyList()
    val groups = part.split(':')
    val last = groups.last()
    if (!mayEndInIpv4 || '.' !in last) return hexWords(groups)
    val quad = ipv4Words(last) ?: return null
    return hexWords(groups.dropLast(1))?.plus(quad)
}

/** Each group as one hex word (1-4 digits, either case), or null if any group isn't one. */
private fun hexWords(groups: List<String>): List<Int>? {
    val words = ArrayList<Int>(groups.size)
    for (group in groups) {
        if (group.length !in 1..4 || !group.all(::isHexDigit)) return null
        words += group.toInt(16)
    }
    return words
}

private fun isHexDigit(c: Char): Boolean = c.isDigit() || c in 'a'..'f' || c in 'A'..'F'

/** A dotted quad as the two IPv6 words it fills. */
private fun ipv4Words(text: String): List<Int>? {
    val quad = parseIpv4(text) ?: return null
    return listOf(
        (quad[0].toInt() and 0xFF shl 8) or (quad[1].toInt() and 0xFF),
        (quad[2].toInt() and 0xFF shl 8) or (quad[3].toInt() and 0xFF),
    )
}

/** Eight 16-bit words as the sixteen big-endian bytes of an IPv6 address. */
private fun ipv6Bytes(words: List<Int>): ByteArray =
    ByteArray(16) { i -> (words[i / 2] shr (if (i % 2 == 0) 8 else 0)).toByte() }

/**
 * RFC 1918 / link-local, plus IPv6 unique-local (fc00::/7). Not loopback: that's what a DNS sinkhole
 * answers, and the server is never on the watch itself.
 */
internal fun InetAddress.isPrivate(): Boolean =
    isSiteLocalAddress || isLinkLocalAddress ||
        (this is Inet6Address && (address[0].toInt() and 0xFE) == 0xFC)
