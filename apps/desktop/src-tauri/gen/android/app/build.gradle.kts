import com.android.build.api.dsl.ApplicationExtension
import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

/** The rules for R8 that git keeps. */
val OWN_RULES = "proguard-rules.pro"

/**
 * The rules for R8 that keep what the core calls through JNI, which the build
 * scripts of the tauri and wry crates write, untracked, wry's beside its
 * Kotlin in the folder of the app's package.
 */
val GENERATED_RULES = listOf(
    "proguard-tauri.pro",
    "src/main/java/org/vaultime/app/generated/proguard-wry.pro",
)

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

// By the type of the new DSL, as android {} reaches the deprecated old one
// while gradle.properties turns the new DSL off.
configure<ApplicationExtension> {
    compileSdk = 37
    namespace = "org.vaultime.app"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "org.vaultime.app"
        minSdk = 29
        targetSdk = 37
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    signingConfigs {
        // The release key the release workflow hands over, so each update
        // installs over the app players have. Builds without it take the
        // debug key, so test builds install.
        System.getenv("VAULTIME_ANDROID_KEYSTORE")?.let { keystore ->
            create("release") {
                storeFile = file(keystore)
                storePassword = System.getenv("VAULTIME_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("VAULTIME_ANDROID_KEY_ALIAS") ?: "vaultime"
                keyPassword = System.getenv("VAULTIME_ANDROID_KEYSTORE_PASSWORD")
            }
        }
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
            optimization {
               enable = true
            }
            // By name, as a file the build scripts write later would be
            // missing from a list of the files found while Gradle configures.
            proguardFiles(OWN_RULES, *GENERATED_RULES.toTypedArray())
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
    // Compressed, the core's library takes less than half its size, which
    // keeps the APK for phones well under the 30 MB some stores take, as it
    // comes close to that uncompressed. Android unpacks it once when it
    // installs the app.
    packaging {
        jniLibs.useLegacyPackaging = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

// R8 strips what the core calls through JNI without the keep rules that the
// build scripts write, so a release build without them stops before R8 and
// says why, instead of making an app that crashes. So does a rules file R8
// would not read, as one a crate starts to write.
abstract class CheckKeepRules : DefaultTask() {
    @get:Internal
    abstract val folder: DirectoryProperty

    @get:Internal
    abstract val read: ListProperty<String>

    @get:Internal
    abstract val generated: ListProperty<String>

    @TaskAction
    fun check() {
        val root = folder.get().asFile
        val missing = generated.get().filterNot { root.resolve(it).isFile }
        if (missing.isNotEmpty()) {
            throw GradleException(
                "Missing in ${root.path}: ${missing.joinToString()}. The build scripts of the tauri and wry " +
                    "crates write these rules, which keep what the core calls through JNI, and a release build " +
                    "without them crashes on start. Build with `npx tauri android build`, whose first build of " +
                    "the core runs those scripts, or put them back from the cache that kept them."
            )
        }
        val unread = root.walkTopDown()
            .onEnter { it.relativeTo(root).invariantSeparatorsPath != "build" }
            .filter { it.isFile && it.extension == "pro" }
            .map { it.relativeTo(root).invariantSeparatorsPath }
            .filterNot { it in read.get() }
            .toList()
        if (unread.isNotEmpty()) {
            throw GradleException(
                "R8 does not read ${unread.joinToString()} in ${root.path}. Add it to the rules the release " +
                    "build names, to GENERATED_RULES if a build script writes it, or delete it if nothing writes " +
                    "it anymore, like the generated code of a package the app had before."
            )
        }
    }
}

val checkKeepRules = tasks.register<CheckKeepRules>("checkKeepRules") {
    folder.set(layout.projectDirectory)
    read.set(listOf(OWN_RULES) + GENERATED_RULES)
    generated.set(GENERATED_RULES)
    // The core's build in Gradle may write them first.
    mustRunAfter(tasks.matching { it.name.startsWith("rustBuild") })
}
tasks.matching { it.name.startsWith("minify") && it.name.endsWith("ReleaseWithR8") }.configureEach {
    dependsOn(checkKeepRules)
}

// With vaultimeApkPerTarget the APK for every target Tauri builds comes with
// one for each of them, which is smaller, from the same build of the core.
if (providers.gradleProperty("vaultimeApkPerTarget").isPresent) {
    afterEvaluate {
        val targets = (findProperty("archList") as? String)?.split(',').orEmpty()
        tasks.named("assembleUniversalRelease") {
            dependsOn(targets.map { "assemble${it.replaceFirstChar(Char::uppercase)}Release" })
        }
    }
}

// The Kotlin half of the core's certificate checks, published by its crate
// next to the code. Only this repository is asked for it, so no build waits
// on Google or Maven Central for a group neither holds.
repositories {
    exclusiveContent {
        forRepository {
            maven {
                url = uri("https://github.com/rustls/rustls-platform-verifier/raw/maven-archive/android-release-support/maven/")
            }
        }
        filter { includeGroup("org.rustls") }
    }
}

// The Kotlin half has to be the version that the crate in Cargo.lock names.
abstract class RustlsVersion : ValueSource<String, RustlsVersion.Params> {
    interface Params : ValueSourceParameters {
        val lockFile: RegularFileProperty
    }

    companion object {
        const val CRATE_NAME = "rustls-platform-verifier-android"
    }

    override fun obtain(): String {
        val lines = parameters.lockFile.get().asFile.readLines()
        val name = lines.indexOfFirst { it.trim() == "name = \"$CRATE_NAME\"" }
        return lines.drop(name + 1)
            .takeIf { name >= 0 }
            ?.firstOrNull { it.trimStart().startsWith("version = ") }
            ?.substringAfter('"')
            ?.substringBefore('"')
            ?.takeIf { it.isNotEmpty() }
            ?: error("$CRATE_NAME not found in Cargo.lock")
    }
}

val rustlsVersion = providers.of(RustlsVersion::class.java) {
    parameters.lockFile.set(layout.projectDirectory.file("../../../Cargo.lock"))
}

configurations.configureEach {
    resolutionStrategy.eachDependency {
        if (requested.group == "org.rustls" && requested.name == "rustls-platform-verifier") {
            useVersion(rustlsVersion.get())
            because("it has to match ${RustlsVersion.CRATE_NAME} in Cargo.lock")
        }
    }
}

dependencies {
    implementation("org.rustls:rustls-platform-verifier")
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.8.0")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.14.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    implementation("androidx.work:work-runtime-ktx:2.12.0")
    testImplementation("junit:junit:4.13.2")
}

apply(from = file("tauri.build.gradle.kts"))
