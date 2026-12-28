package com.plyg.airlink

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.wifi.WifiNetworkSpecifier
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.net.Inet4Address

/**
 * A computer's own Wi-Fi network (opened in Konrul on the computer, without internet), joined for
 * Konrul alone: Android's WifiNetworkSpecifier asks once (its own dialog) and keeps the phone's
 * internet on its own networks. Once joined, the native side ties Konrul's socket to the network
 * (by its handle) and reaches the computer at the gateway the network's DHCP server gave. It stays
 * joined until left here, the computer closes it, or Konrul's process ends.
 */
object ComputerNetwork {
    // What the native side reads: 0 none, 1 joining, 2 joined, 3 failed.
    @Volatile private var state = 0
    @Volatile private var gateway = ""
    @Volatile private var handle = 0L
    @Volatile private var error = ""
    private var callback: ConnectivityManager.NetworkCallback? = null

    /** `state\tgateway\tnetwork handle\terror`. */
    fun snapshot(): String = "$state\t$gateway\t$handle\t$error"

    private fun connectivity(): ConnectivityManager? =
        AirLinkService.appContext?.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager

    private fun gatewayOf(lp: LinkProperties?): String {
        if (lp == null) return ""
        if (Build.VERSION.SDK_INT >= 30) {
            val dhcp = lp.dhcpServerAddress
            if (dhcp is Inet4Address) return dhcp.hostAddress ?: ""
        }
        return lp.routes.mapNotNull { it.gateway }.firstOrNull { it is Inet4Address && !it.isAnyLocalAddress }
            ?.hostAddress ?: ""
    }

    fun join(ssid: String, password: String) {
        Handler(Looper.getMainLooper()).post {
            release()
            val cm = connectivity() ?: return@post fail("generic")
            state = 1
            error = ""
            val specifier = try {
                WifiNetworkSpecifier.Builder().setSsid(ssid).setWpa2Passphrase(password).build()
            } catch (_: IllegalArgumentException) {
                return@post fail("password")
            }
            val request = NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .setNetworkSpecifier(specifier)
                .build()
            val cb = object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    if (callback !== this) return
                    handle = network.networkHandle
                    gateway = gatewayOf(cm.getLinkProperties(network))
                    if (gateway.isNotEmpty()) state = 2
                }

                override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) {
                    if (callback !== this || state != 1) return
                    handle = network.networkHandle
                    gateway = gatewayOf(lp)
                    if (gateway.isNotEmpty()) state = 2
                }

                override fun onUnavailable() {
                    if (callback === this) fail("unavailable")
                }

                override fun onLost(network: Network) {
                    if (callback !== this) return
                    release()
                    state = 0
                }
            }
            callback = cb
            try {
                cm.requestNetwork(request, cb, 60_000)
            } catch (_: RuntimeException) {
                callback = null
                fail("generic")
            }
        }
    }

    fun leave() {
        Handler(Looper.getMainLooper()).post {
            release()
            state = 0
            error = ""
        }
    }

    private fun release() {
        val cb = callback ?: return
        callback = null
        try { connectivity()?.unregisterNetworkCallback(cb) } catch (_: RuntimeException) {}
        gateway = ""
        handle = 0L
    }

    private fun fail(why: String) {
        release()
        state = 3
        error = why
    }
}
