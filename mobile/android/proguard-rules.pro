# Libraries own consumer rules keep these classes but, under R8 full mode, not their no-arg
# constructors, which Room and the ML Kit/Firebase component loader call reflectively.
-keep class * extends androidx.room.RoomDatabase { <init>(); }
-keep class * implements com.google.firebase.components.ComponentRegistrar { <init>(); }
