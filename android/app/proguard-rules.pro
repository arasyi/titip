# The QR scanner creates these by name. Its own rule keeps the classes but not their constructors,
# which current R8 versions then remove, and the scanner crashes when it is opened.
-keep class * implements com.google.firebase.components.ComponentRegistrar { <init>(); }
