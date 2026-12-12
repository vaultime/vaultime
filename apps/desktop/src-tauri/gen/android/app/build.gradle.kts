import com.android.build.api.dsl.ApplicationExtension
import groovy.json.JsonOutput
import java.util.Properties
import javax.inject.Inject
import javax.xml.parsers.DocumentBuilderFactory
import org.gradle.api.artifacts.component.ComponentIdentifier
import org.gradle.api.artifacts.component.ModuleComponentIdentifier
import org.gradle.api.artifacts.result.ResolvedComponentResult
import org.gradle.api.artifacts.result.ResolvedDependencyResult
import org.gradle.api.attributes.Category
import org.gradle.process.ExecOperations
import org.jetbrains.kotlin.gradle.dsl.JvmTarget
import org.w3c.dom.Element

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

// The Java and Kotlin libraries a build packs join the third-party notices,
// in an asset that Settings, About reads on a phone through NoticesPlugin.
// The notices Tauri writes cannot hold them, as the pages are built into the
// core before Gradle runs. Each library comes with the licenses its Maven
// file names, so a new one shows up with its license by itself.
abstract class AndroidNotices : DefaultTask() {
    /** The libraries the build packs, as Gradle resolved them. */
    @get:Input
    abstract val libraries: Property<ResolvedComponentResult>

    /** The Maven files of those libraries and of their parents. */
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.NONE)
    abstract val mavenFiles: ConfigurableFileCollection

    /**
     * Libraries a crate the core links publishes, by group and name, with
     * that crate, whose license and address the notices take, as the Maven
     * file may name neither.
     */
    @get:Input
    abstract val crates: MapProperty<String, String>

    /** The script that writes the notices and what it reads of the crates and npm packages. */
    @get:InputFiles
    @get:PathSensitive(PathSensitivity.RELATIVE)
    abstract val sources: ConfigurableFileCollection

    /** The root of the repository, where the script runs. */
    @get:Internal
    abstract val repository: DirectoryProperty

    @get:OutputDirectory
    abstract val output: DirectoryProperty

    @get:Inject
    abstract val exec: ExecOperations

    /** What the notices take of a library's Maven file. */
    data class Pom(val coordinates: String, val parent: String?, val licenses: List<String>, val home: String?)

    companion object {
        /** The asset the notices go in. Same as NOTICES_ASSET in NoticesPlugin.kt. */
        const val ASSET = "third-party-notices.txt"

        /**
         * How many parents up a library's Maven file is followed for its
         * licenses and address, as many name them only in a parent.
         */
        const val PARENT_LEVELS = 4

        /** Gradle's categories of a platform. */
        val PLATFORMS = setOf(Category.REGULAR_PLATFORM, Category.ENFORCED_PLATFORM)

        /** What a Maven file names, as text without Maven's placeholders. */
        private fun Element.text(name: String): String? =
            child(name)?.textContent?.trim()?.takeIf { it.isNotEmpty() && "\${" !in it }

        private fun Element.children(name: String): List<Element> =
            (0 until childNodes.length).map(childNodes::item).filterIsInstance<Element>().filter { it.tagName == name }

        private fun Element.child(name: String): Element? = children(name).firstOrNull()

        /** What the notices take of the Maven file at `file`. */
        fun readPom(file: File): Pom {
            val factory = DocumentBuilderFactory.newInstance().apply {
                // A Maven file needs no document type, through which it could
                // reach for other files.
                setFeature("http://apache.org/xml/features/disallow-doctype-decl", true)
                isXIncludeAware = false
                isExpandEntityReferences = false
            }
            val project = factory.newDocumentBuilder().parse(file).documentElement
            val parent = project.child("parent")
            val group = project.text("groupId") ?: parent?.text("groupId")
            val version = project.text("version") ?: parent?.text("version")
            val licenses = project.child("licenses")?.children("license").orEmpty().mapNotNull { license ->
                val name = license.text("name")
                val url = license.text("url")
                if (name != null && url != null) "$name ($url)" else name ?: url
            }
            return Pom(
                coordinates = "$group:${project.text("artifactId")}:$version",
                parent = parent?.let { listOf(it.text("groupId"), it.text("artifactId"), it.text("version")) }
                    ?.takeIf { parts -> parts.all { it != null } }
                    ?.joinToString(":"),
                licenses = licenses,
                home = project.text("url") ?: project.child("scm")?.text("url"),
            )
        }
    }

    @TaskAction
    fun write() {
        val poms = mavenFiles.files.map { readPom(it) }.associateBy(Pom::coordinates)
        // The first of `pom` and its parents that names `what`.
        fun <T : Any> inherited(pom: Pom, what: (Pom) -> T?): T? =
            generateSequence(pom) { it.parent?.let(poms::get) }.take(PARENT_LEVELS + 1).firstNotNullOfOrNull(what)

        val seen = mutableSetOf<ComponentIdentifier>()
        val waiting = ArrayDeque(listOf(libraries.get()))
        val modules = mutableListOf<ModuleComponentIdentifier>()
        while (waiting.isNotEmpty()) {
            val component = waiting.removeFirst()
            if (!seen.add(component.id)) continue
            // A platform, like a bill of materials, only aligns versions and
            // packs nothing.
            val platform = component.variants.isNotEmpty() && component.variants.all { variant ->
                val category = variant.attributes.keySet().firstOrNull { it.name == Category.CATEGORY_ATTRIBUTE.name }
                category?.let { variant.attributes.getAttribute(it).toString() } in PLATFORMS
            }
            if (!platform) (component.id as? ModuleComponentIdentifier)?.let(modules::add)
            component.dependencies.filterIsInstance<ResolvedDependencyResult>()
                .filterNot { it.isConstraint }
                .forEach { waiting.add(it.selected) }
        }
        val listed = modules.map { id ->
            val name = "${id.group}:${id.module}"
            crates.get()[name]?.let { crate ->
                return@map mapOf("name" to name, "version" to id.version, "crate" to crate)
            }
            val coordinates = "$name:${id.version}"
            val pom = poms[coordinates] ?: throw GradleException("Gradle found no Maven file of $coordinates.")
            val license = inherited(pom) { it.licenses.takeIf(List<String>::isNotEmpty)?.joinToString(" / ") }
                ?: throw GradleException(
                    "$coordinates names no license in its Maven file or the parents it names, so the notices " +
                        "cannot say under which license the app packs it. Check its license before the app packs " +
                        "it, and name the crate it comes from in the crates of AndroidNotices if a crate the core " +
                        "links publishes it.",
                )
            mapOf(
                "name" to name,
                "version" to id.version,
                "license" to license,
                "home" to (inherited(pom, Pom::home) ?: "no address in its Maven files"),
            )
        }
        val list = temporaryDir.resolve("android-libraries.json")
        list.writeText(JsonOutput.toJson(listed))
        exec.exec {
            workingDir(repository.get().asFile)
            commandLine(
                "node",
                "scripts/third-party-notices.mjs",
                "--android",
                list.path,
                output.get().file(ASSET).asFile.path,
            )
        }
    }
}

/**
 * The Maven files of the libraries `runtime` resolves and of their parents,
 * one level a configuration, for the notices of `variant`. Each adds what it
 * fetches only once Gradle resolves it, so a build without the notices
 * fetches none.
 */
fun noticeMavenFiles(variant: String, runtime: Configuration): List<Configuration> {
    val levels = mutableListOf(
        configurations.create("${variant}NoticeMavenFiles") {
            isCanBeConsumed = false
            withDependencies {
                runtime.incoming.resolutionResult.allComponents
                    .mapNotNull { it.id as? ModuleComponentIdentifier }
                    .forEach { add(project.dependencies.create("${it.group}:${it.module}:${it.version}@pom")) }
            }
        },
    )
    repeat(AndroidNotices.PARENT_LEVELS) { level ->
        val below = levels.last()
        levels += configurations.create("${variant}NoticeParents$level") {
            isCanBeConsumed = false
            withDependencies {
                below.files.mapNotNull { AndroidNotices.readPom(it).parent }.distinct()
                    .forEach { add(project.dependencies.create("$it@pom")) }
            }
        }
    }
    return levels
}

androidComponents {
    onVariants { variant ->
        val runtime = variant.runtimeConfiguration
        val root = file("../../../../../..")
        val notices = tasks.register<AndroidNotices>("${variant.name}Notices") {
            libraries.set(runtime.incoming.resolutionResult.rootComponent)
            mavenFiles.from(noticeMavenFiles(variant.name, runtime))
            // The Kotlin half of the certificate checks, see RustlsVersion.
            crates.put("org.rustls:rustls-platform-verifier", RustlsVersion.CRATE_NAME)
            repository.set(root)
            sources.from(
                root.resolve("scripts/third-party-notices.mjs"),
                root.resolve("apps/desktop/package-lock.json"),
                root.resolve("apps/desktop/src-tauri/Cargo.lock"),
            )
        }
        variant.sources.assets?.addGeneratedSourceDirectory(notices, AndroidNotices::output)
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
    implementation("androidx.webkit:webkit:1.18.0")
    implementation("androidx.appcompat:appcompat:1.8.0")
    implementation("androidx.activity:activity-ktx:1.13.0")
    implementation("com.google.android.material:material:1.14.0")
    implementation("androidx.lifecycle:lifecycle-process:2.11.1")
    implementation("androidx.work:work-runtime-ktx:2.12.0")
    testImplementation("junit:junit:4.13.2")
}

apply(from = file("tauri.build.gradle.kts"))
