# UniFFI and JNA Proguard preservation rules
-keep class com.voicekey.core.** { *; }
-keep class com.voicekey.core.ffi.** { *; }
-keep class com.sun.jna.** { *; }
-keepclassmembers class * extends com.sun.jna.Structure {
    <fields>;
}
-keepclassmembers class * implements com.sun.jna.Structure$ByReference {
    <fields>;
}
-keepclassmembers class * implements com.sun.jna.Structure$ByValue {
    <fields>;
}
-keepclassmembers class * implements com.sun.jna.Library {
    <methods>;
}
-keep class * implements com.sun.jna.Callback { *; }
-dontwarn java.awt.**
