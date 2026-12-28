# A stand-in for Claude's API and the Gemini API, for use inside a VM. It stores every request in a folder and
# answers with "pong". If the last message is "run: COMMAND", or "read: PATH" for Claude, it asks the agent to do this
# first.
use strict;
use warnings;
use IO::Socket::INET;

my ($port, $folder) = @ARGV;
my $server = IO::Socket::INET->new(
    LocalAddr => "127.0.0.1", LocalPort => $port, Listen => 50, ReuseAddr => 1) or die "listen: $@";
mkdir $folder or die "$folder: $!";

sub claude {
    my ($body) = @_;
    # The last message is the last one in the text. Results of a command come after it.
    my ($verb, $argument) = $body =~ /.*"(run|read): ((?:[^"\\]|\\.)*)"/s;
    my @block = ('{"type":"text","text":""}', '{"type":"text_delta","text":"pong"}', "end_turn");
    if (defined $verb && $body !~ /"type":"tool_result"/) {
        my ($tool, $name) = $verb eq "run" ? ("Bash", "command") : ("Read", "file_path");
        my $input = "{\"$name\":\"$argument\"}";
        $input =~ s/(["\\])/\\$1/g;
        @block = ("{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"$tool\",\"input\":{}}",
            "{\"type\":\"input_json_delta\",\"partial_json\":\"$input\"}", "tool_use");
    }
    my $message = '{"id":"m","type":"message","role":"assistant","model":"claude","content":[],'
        . '"stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":1,"output_tokens":1}}';
    my @events = (
        [message_start => "\"message\":$message"],
        [content_block_start => "\"index\":0,\"content_block\":$block[0]"],
        [content_block_delta => "\"index\":0,\"delta\":$block[1]"],
        [content_block_stop => '"index":0'],
        [message_delta => "\"delta\":{\"stop_reason\":\"$block[2]\",\"stop_sequence\":null},"
            . '"usage":{"output_tokens":1}'],
        [message_stop => '"x":0'],
    );
    return join "", map { "event: $_->[0]\ndata: {\"type\":\"$_->[0]\",$_->[1]}\n\n" } @events;
}

sub gemini {
    my ($body) = @_;
    my $part = '{"text":"pong"}';
    # Antigravity puts marks around what the user has said.
    if ($body =~ /.*USER_REQUEST\\u003e\\nrun: (.*?)\\n\\u003c/s && substr($body, $+[0]) !~ /"functionResponse"/) {
        $part = '{"functionCall":{"name":"run_command","args":'
            . "{\"CommandLine\":\"$1\",\"WaitMsBeforeAsync\":10000,\"toolSummary\":\"run\"}}}";
    }
    return "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[$part]},"
        . '"finishReason":"STOP","index":0}],"usageMetadata":{"promptTokenCount":1,'
        . "\"candidatesTokenCount\":1,\"totalTokenCount\":2}}\r\n\r\n";
}

my $count = 0;
$SIG{CHLD} = "IGNORE";
while (my $client = $server->accept) {
    $count++;
    next if fork;
    my $number = 0;
    while (my $request = <$client>) {
        my $length = 0;
        while (my $header = <$client>) {
            last if $header =~ /^\r?\n/;
            $request .= $header;
            $length = $1 if $header =~ /^content-length: *(\d+)/i;
        }
        read $client, my ($body), $length;
        my $answer =
            $request =~ m{^POST /v1/messages[? ]} ? \&claude
            : $request =~ m{^POST /v1beta/models/[^ ]+:streamGenerateContent} ? \&gemini
            : undef;
        my $kind = $answer ? "message" : "other";
        my $name = sprintf "%s/%s-%03d-%d", $folder, $kind, $count, $number++;
        open my $file, ">", $name or die;
        print $file $request, "\n", $body;
        close $file;
        my ($type, $text) =
            $answer ? ("text/event-stream", $answer->($body)) : ("application/json", "{}");
        print $client "HTTP/1.1 200 OK\r\nContent-Type: $type\r\n",
            "Content-Length: ", length $text, "\r\n\r\n", $text;
        $client->flush;
    }
    exit;
}
