package id.titip.chat;

import android.app.*;
import android.content.*;
import android.os.Bundle;
import android.util.Log;
import java.util.ArrayList;
import java.util.List;

/** Stands in for a chat app in scripts/e2e-notes.sh: shows messages, and writes down what its buttons are used for. */
public class Chat extends BroadcastReceiver {
    static final List<Notification.MessagingStyle.Message> said = new ArrayList<>();
    static final Person ME = new Person.Builder().setName("Me").build();

    @Override public void onReceive(Context c, Intent i) {
        NotificationManager m = c.getSystemService(NotificationManager.class);
        m.createNotificationChannel(new NotificationChannel("loud", "Messages", NotificationManager.IMPORTANCE_HIGH));
        m.createNotificationChannel(new NotificationChannel("silent", "Silent", NotificationManager.IMPORTANCE_LOW));
        String act = String.valueOf(i.getStringExtra("act")), text = i.getStringExtra("text");
        switch (act) {
            case "say" -> { said.add(new Notification.MessagingStyle.Message(text, System.currentTimeMillis(), new Person.Builder().setName("Ana").build())); show(c, m); }
            case "reply" -> {
                Bundle b = RemoteInput.getResultsFromIntent(i);
                String got = b == null ? "nothing" : String.valueOf(b.getCharSequence("answer"));
                Log.i("TestChat", "reply: " + got);
                said.add(new Notification.MessagingStyle.Message(got, System.currentTimeMillis(), (Person) null));
                show(c, m);
            }
            case "read" -> { Log.i("TestChat", "read"); said.clear(); m.cancel(1); }
            case "silent" -> m.notify(2, new Notification.Builder(c, "silent").setSmallIcon(android.R.drawable.sym_action_chat).setContentTitle("Silent").setContentText(text).build());
            case "ongoing" -> m.notify(3, new Notification.Builder(c, "loud").setSmallIcon(android.R.drawable.sym_action_chat).setContentTitle("Ongoing").setContentText(text).setOngoing(true).build());
            case "plain" -> m.notify(4, new Notification.Builder(c, "loud").setSmallIcon(android.R.drawable.sym_action_chat).setContentTitle("Plain").setContentText(text).build());
            case "clear" -> { said.clear(); m.cancelAll(); }
        }
    }

    static PendingIntent intent(Context c, String act, int flags) {
        return PendingIntent.getBroadcast(c, act.hashCode(), new Intent(c, Chat.class).putExtra("act", act), flags | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    static void show(Context c, NotificationManager m) {
        Notification.MessagingStyle style = new Notification.MessagingStyle(ME);
        said.forEach(style::addMessage);
        Notification.Action reply = new Notification.Action.Builder(null, "Reply", intent(c, "reply", PendingIntent.FLAG_MUTABLE))
            .addRemoteInput(new RemoteInput.Builder("answer").setLabel("Reply").build()).build();
        Notification.Action read = new Notification.Action.Builder(null, "Mark as read", intent(c, "read", PendingIntent.FLAG_IMMUTABLE)).build();
        m.notify(1, new Notification.Builder(c, "loud").setSmallIcon(android.R.drawable.sym_action_chat).setStyle(style).addAction(reply).addAction(read).build());
    }
}
