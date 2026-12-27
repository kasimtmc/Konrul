import java.util.Properties
import javax.inject.Inject
import org.gradle.process.ExecOperations

plugins {
    id("com.android.application")
}

// Konrul on Android: KompozActivity (the `:kompoz` module) showing Konrul's library, libkonrul.so — app-rs built as a
// cdylib by cargo-ndk for each ABI (`cargoNdk` below), from AirLink's workspace two folders up. Its Kotlin (the
// service, the notification listener, SMS and calls, the screen share, fling…) is the C++ app's, moved as each part is
// ported.
val airlinkWorkspace: File = rootProject.file("../..").canonicalFile
val rustAbis: List<String> =
    providers.gradleProperty("konrul.abis").get().split(',').map(String::trim).filter(String::isNotEmpty)
val minSdkLevel = 29
val ndkRelease = "29.0.14206865"

// VERSION at the repository's root, for every platform (as the C++ app's build): 0.5.6 -> 5060. A last digit for
// Google Play's own rebuilds of one VERSION (konrul.playRevision in gradle.properties, back to 0 when VERSION
// changes): 0.5.6 -> 5060, its Play rebuild 0.5.6.1 -> 5061.
val version: String = rootProject.file("../../VERSION").readText().trim()
val versionBase: Int = version.split(".").map { it.takeWhile(Char::isDigit).toInt() }
    .let { (major, minor, patch) -> (major * 10000 + minor * 100 + patch) * 10 }
val playRevision: Int = (findProperty("konrul.playRevision") as String?)?.toInt() ?: 0
val playVersion: String = if (playRevision > 0) "$version.$playRevision" else version

android {
    namespace = "com.plyg.airlink"
    compileSdk {
        version = release(36)
    }
    ndkVersion = ndkRelease

    defaultConfig {
        applicationId = "com.plyg.airlink"
        manifestPlaceholders["kompozrLibrary"] = "konrul"
        minSdk = minSdkLevel
        targetSdk = 36
        versionCode = versionBase
        versionName = version
        ndk {
            abiFilters += rustAbis
        }
    }

    buildFeatures {
        buildConfig = true
    }

    // Signing, debug and release alike, with Konrul's key, which all of plyGround's apps share (a signature permission,
    // com.plyg.permission.AIRLINK_API, joins them): from the environment (CI secrets) AIRLINK_KEYSTORE (the .jks file),
    // AIRLINK_KEYSTORE_PASSWORD, AIRLINK_KEY_ALIAS, AIRLINK_KEY_PASSWORD; or else on this computer from
    // ~/.android-keys/plyground.properties (storeFile, storePassword, keyAlias, keyPassword; never in a repository).
    // Without either a release build is unsigned and a debug one takes Android's debug key.
    val local = Properties().apply {
        File(System.getProperty("user.home"), ".android-keys/plyground.properties").takeIf { it.isFile }
            ?.inputStream()?.use { load(it) }
    }
    fun key(env: String, prop: String): String? = System.getenv(env)?.takeIf { it.isNotEmpty() } ?: local.getProperty(prop)?.takeIf { it.isNotEmpty() }
    val keystore = key("AIRLINK_KEYSTORE", "storeFile")?.let { File(it.replaceFirst("~", System.getProperty("user.home"))) }?.takeIf { it.isFile }
    val keystorePassword = key("AIRLINK_KEYSTORE_PASSWORD", "storePassword")
    signingConfigs {
        if (keystore != null && keystorePassword != null) create("konrul") {
            storeFile = keystore
            storePassword = keystorePassword
            keyAlias = key("AIRLINK_KEY_ALIAS", "keyAlias")
            keyPassword = key("AIRLINK_KEY_PASSWORD", "keyPassword") ?: keystorePassword
        }
    }
    val konrulKey = signingConfigs.findByName("konrul")

    // Where the copy comes from. github: the APK on GitHub's releases, which updates itself from them
    // (REQUEST_INSTALL_PACKAGES). play: Google Play's, which Play updates; it has neither that permission
    // (src/play/AndroidManifest.xml) nor Konrul's own update check (BuildConfig.PLAY: model/updates.rs asks
    // MainActivity.playBuild).
    flavorDimensions += "store"
    productFlavors {
        create("github") {
            dimension = "store"
            buildConfigField("boolean", "PLAY", "false")
        }
        create("play") {
            dimension = "store"
            versionCode = versionBase + playRevision
            versionName = playVersion
            buildConfigField("boolean", "PLAY", "true")
        }
    }

    buildTypes {
        getByName("release") {
            // Rust reaches Kotlin's classes and methods by name (JNI): no shrinking.
            isMinifyEnabled = false
            if (konrulKey != null) signingConfig = konrulKey
        }
        getByName("debug") {
            if (konrulKey != null) signingConfig = konrulKey
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    // (KompozR's modules Konrul's crate links: the settings find them from its Cargo.toml's features)
    @Suppress("UNCHECKED_CAST")
    for (module in gradle.extra["kompozrModules"] as List<String>) {
        implementation(project(module))
    }
}

/**
 * The app's Rust library for each ABI: `cargo ndk … rustc -p konrul --lib --crate-type cdylib` (the crate is an
 * rlib for the desktop's program and tests; only here a cdylib), each `.so` put where AGP packs it. Cargo knows
 * what is up to date: it runs each build (in a second when nothing changed).
 */
abstract class CargoNdk : DefaultTask() {
    @get:Input abstract val abis: ListProperty<String>
    @get:Input abstract val crate: Property<String>
    @get:Input abstract val profile: Property<String>
    @get:Input abstract val workspace: Property<String>
    @get:Input abstract val ndkDirectory: Property<String>
    @get:Input abstract val platform: Property<Int>
    // (konrul.prebuiltRust=true: the library cargo-ndk already built, packed without building it again)
    @get:Input abstract val prebuilt: Property<Boolean>
    @get:OutputDirectory abstract val output: DirectoryProperty
    @get:Inject abstract val exec: ExecOperations

    @TaskAction
    fun build() {
        val out = output.get().asFile
        out.deleteRecursively()
        val cargo = mutableListOf("ndk")
        abis.get().forEach { cargo += listOf("-t", it) }
        cargo += listOf("--platform", platform.get().toString(), "rustc", "-p", crate.get(), "--lib")
        cargo += listOf("--crate-type", "cdylib", "--profile", profile.get())
        if (!prebuilt.get()) exec.exec {
            workingDir = File(workspace.get())
            executable = "cargo"
            args(cargo)
            environment("ANDROID_NDK_HOME", ndkDirectory.get())
        }
        val target = System.getenv("CARGO_TARGET_DIR")?.let(::File) ?: File(workspace.get(), "target")
        val profileDir = if (profile.get() == "dev") "debug" else profile.get()
        val triples = mapOf(
            "arm64-v8a" to "aarch64-linux-android",
            "x86_64" to "x86_64-linux-android",
            "armeabi-v7a" to "armv7-linux-androideabi",
            "x86" to "i686-linux-android",
        )
        for (abi in abis.get()) {
            val triple = triples[abi] ?: throw GradleException("no Rust target for the ABI $abi")
            val library = "lib${crate.get().replace('-', '_')}.so"
            val built = File(target, "$triple/$profileDir/$library")
            if (!built.isFile) throw GradleException("cargo-ndk left no $built")
            built.copyTo(File(out, "$abi/$library"), overwrite = true)
            // (the C++ runtime the library links: openh264's decoder is C++, built against the NDK's shared one)
            File(ndkDirectory.get(), "toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/$triple/libc++_shared.so")
                .copyTo(File(out, "$abi/libc++_shared.so"), overwrite = true)
        }
    }
}

val cargoNdk = tasks.register<CargoNdk>("cargoNdk") {
    abis.set(rustAbis)
    crate.set("konrul")
    profile.set(providers.gradleProperty("konrul.cargoProfile"))
    workspace.set(airlinkWorkspace.path)
    ndkDirectory.set(androidComponents.sdkComponents.sdkDirectory.map { it.dir("ndk/$ndkRelease").asFile.path })
    platform.set(minSdkLevel)
    prebuilt.set(providers.gradleProperty("konrul.prebuiltRust").map { it.toBoolean() }.orElse(false))
    output.set(layout.buildDirectory.dir("rustJniLibs"))
    outputs.upToDateWhen { false }
}

androidComponents {
    onVariants { variant ->
        variant.sources.jniLibs?.addGeneratedSourceDirectory(cargoNdk, CargoNdk::output)
    }
}
