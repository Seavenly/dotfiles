package android.net

import java.net.URI

class Uri private constructor(private val parsed: URI) {
    val scheme: String? get() = parsed.scheme
    val host: String? get() = parsed.host
    val port: Int get() = parsed.port
    val userInfo: String? get() = parsed.userInfo
    val path: String? get() = parsed.path
    val encodedFragment: String? get() = parsed.rawFragment
    val pathSegments: List<String> get() = parsed.path.orEmpty().split('/').filter(String::isNotEmpty)
    override fun equals(other: Any?): Boolean = other is Uri && other.parsed == parsed
    override fun hashCode(): Int = parsed.hashCode()
    override fun toString(): String = parsed.toString()

    companion object {
        @JvmStatic fun parse(address: String): Uri = Uri(URI.create(address))
    }
}
