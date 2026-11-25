# libclient.so binds to MoblBridge by name: its `external fun`s (JNI RegisterNatives-free, looked up as
# Java_com_github_wintersteve25_mobl_MoblBridge_*) and the @JvmStatic methods host.rs calls (call_static_method:
# textInputConfig, textInputActive, textStateChanged, backEnabled, sync, emojiFont, invoke).
-keep class com.github.wintersteve25.mobl.MoblBridge { *; }
