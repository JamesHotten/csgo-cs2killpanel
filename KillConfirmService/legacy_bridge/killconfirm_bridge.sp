#pragma semicolon 1
#pragma newdecls required

#include <sourcemod>

public Plugin myinfo =
{
    name = "KillConfirm Legacy Bridge",
    author = "KillConfirmGameBar",
    description = "Exposes Legacy death and bot-control events to the local overlay service",
    version = "0.6.0",
    url = ""
};

char g_LogPath[PLATFORM_MAX_PATH];
// A takeover belongs to a specific user, not a reusable client slot. The
// controlled counter is per takeover, independent of the KC4/GSI ordinal.
enum struct ControlState
{
    int ownerUid;
    int ownerSerial;
    int team;
    int botUid;
    int kills;
    bool dead;
    float heUntil;
    float fireUntil;
    char botName[MAX_NAME_LENGTH];
    char botAuth[64];
}
ControlState g_Control[MAXPLAYERS + 1];
int g_TargetCount[MAXPLAYERS + 1];
// Unlike KC4 counts, this includes every enemy kill by the controller
// across their own life and all takeovers since an observed round_start.
int g_RoundOrdinal[MAXPLAYERS + 1];
bool g_HaveRoundStart;

public void OnPluginStart()
{
    BuildPath(Path_SM, g_LogPath, sizeof(g_LogPath), "logs/killconfirm_bridge.log");
    HookEvent("player_death", Event_PlayerDeath, EventHookMode_Post);
    HookEventEx("bot_takeover", Event_BotTakeover, EventHookMode_Post);
    HookEvent("player_spawn", Event_PlayerSpawn, EventHookMode_Post);
    if (!HookEventEx("grenade_thrown", Event_GrenadeThrown, EventHookMode_Post))
        HookEventEx("weapon_fire", Event_GrenadeThrown, EventHookMode_Post);
    HookEvent("round_start", Event_RoundStart, EventHookMode_PostNoCopy);
    HookEvent("bomb_planted", Event_Objective, EventHookMode_Post);
    HookEvent("bomb_defused", Event_Objective, EventHookMode_Post);
    HookEvent("player_team", Event_PlayerTeam, EventHookMode_Post);
    WriteBridgeLine("READY|version=0.6.0");
}

public void Event_PlayerSpawn(Event event, const char[] name, bool dontBroadcast)
{
    int client = GetClientOfUserId(event.GetInt("userid"));
    if (client > 0 && g_Control[client].dead) ClearControlState(client);
}

bool HasControl(int client)
{
    return IsUsableClient(client) && g_Control[client].botUid > 0
        && g_Control[client].ownerUid == GetClientUserId(client)
        && g_Control[client].ownerSerial == GetClientSerial(client)
        && g_Control[client].team == GetClientTeam(client);
}

bool IsHE(const char[] weapon)
{
    return StrEqual(weapon, "hegrenade", false) || StrEqual(weapon, "frag_grenade", false);
}

bool IsFire(const char[] weapon)
{
    return StrEqual(weapon, "inferno", false) || StrEqual(weapon, "molotov", false)
        || StrEqual(weapon, "incgrenade", false) || StrEqual(weapon, "firebomb", false);
}

public void Event_GrenadeThrown(Event event, const char[] name, bool dontBroadcast)
{
    int client = GetClientOfUserId(event.GetInt("userid"));
    if (!HasControl(client) || g_Control[client].dead) return;
    char weapon[64];
    event.GetString("weapon", weapon, sizeof(weapon));
    int offset = StrContains(weapon, "weapon_", false) == 0 ? 7 : 0;
    // Only retain a throw witnessed during this life. Do not refresh the
    // deadline on damage or death: one fire can kill several players.
    if (IsHE(weapon[offset])) g_Control[client].heUntil = GetGameTime() + 4.0;
    else if (IsFire(weapon[offset])) g_Control[client].fireUntil = GetGameTime() + 12.0;
}

bool MatchesDelayedThrow(int attacker, const char[] weapon)
{
    if (IsPlayerAlive(attacker)) return false;
    int offset = StrContains(weapon, "weapon_", false) == 0 ? 7 : 0;
    float now = GetGameTime();
    return (IsHE(weapon[offset]) && now < g_Control[attacker].heUntil)
        || (IsFire(weapon[offset]) && now < g_Control[attacker].fireUntil);
}

public void Event_PlayerTeam(Event event, const char[] name, bool dontBroadcast)
{
    int client = GetClientOfUserId(event.GetInt("userid"));
    if (client > 0)
    {
        g_TargetCount[client] = 0;
        g_RoundOrdinal[client] = 0;
        ClearControlState(client);
    }
}

bool UniqueTeamName(int client, const char[] actor)
{
    if (!IsUsableClient(client) || !actor[0] || StrEqual(actor, "none")) return false;
    char other[MAX_NAME_LENGTH];
    for (int i = 1; i <= MaxClients; i++)
    {
        if (!IsUsableClient(i) || GetClientTeam(i) != GetClientTeam(client)) continue;
        GetClientName(i, other, sizeof(other));
        Sanitize(other, sizeof(other));
        if (StrEqual(actor, other) != (client == i)) return false;
    }
    return true;
}

// Positional fields are sanitised; unknown Steam IDs on LAN/Mod servers
// require a unique current name and matching team on the receiving side.
void WriteEvidence(int client, const char[] kind, const char[] weapon, int hs, const char[] victim, int penetrated = 0)
{
    char actor[MAX_NAME_LENGTH], auth[64], line[640];
    DescribeClient(client, actor, sizeof(actor), auth, sizeof(auth));
    Sanitize(actor, sizeof(actor));
    if (StrEqual(auth, "unknown") || StrEqual(auth, "BOT") || StrEqual(auth, "0"))
    {
        if (!UniqueTeamName(client, actor)) return;
    }
    FormatEx(line, sizeof(line), "KC4|%s|%s|%d|%s|%d|%s|%d|%s|%d|%d",
        kind, auth, GetClientTeam(client), actor, g_TargetCount[client], weapon, hs,
        victim, HasControl(client) && !g_Control[client].dead, GetGameTickCount());
    WriteDeathEvidence(line, penetrated);
}

// Keep KC4 and DEATH on one line per kill. Ordinary kills and objectives keep
// the exact 0.4 layout. The optional value is an object count, not a flag.
void WriteDeathEvidence(const char[] line, int penetrated)
{
    if (penetrated > 0)
        LogToFileEx(g_LogPath, "%s|penetrated=%d", line, penetrated);
    else
        WriteBridgeLine(line);
}

public void Event_Objective(Event event, const char[] name, bool dontBroadcast)
{
    int client = GetClientOfUserId(event.GetInt("userid"));
    if (!IsUsableClient(client)) return;
    if (StrEqual(name, "bomb_planted"))
        WriteEvidence(client, "bomb_plant", "", 0, "");
    else
        WriteEvidence(client, "bomb_defuse", "", 0, "");
}

public void OnMapStart()
{
    g_HaveRoundStart = false;
    ClearAllControlState();
}

public void OnClientDisconnect(int client)
{
    g_TargetCount[client] = 0;
    g_RoundOrdinal[client] = 0;
    ClearControlState(client);
}

public void Event_RoundStart(Event event, const char[] name, bool dontBroadcast)
{
    g_HaveRoundStart = true;
    for (int i = 1; i <= MaxClients; i++) g_TargetCount[i] = 0;
    ClearAllControlState();
}

public void Event_PlayerDeath(Event event, const char[] name, bool dontBroadcast)
{
    int attackerUserId = event.GetInt("attacker");
    int victimUserId = event.GetInt("userid");
    int attacker = GetClientOfUserId(attackerUserId);
    int victim = GetClientOfUserId(victimUserId);
    // A suicide ends control too, but is never itself a kill. Only a live
    // throw may survive this edge; a later spawn or round resets both timers.
    if (HasControl(victim))
    {
        float now = GetGameTime();
        if (now < g_Control[victim].heUntil || now < g_Control[victim].fireUntil)
            g_Control[victim].dead = true;
        else
            ClearControlState(victim);
    }
    if (!IsUsableClient(attacker) || !IsUsableClient(victim) || attacker == victim
        || GetClientTeam(attacker) < 2 || GetClientTeam(victim) < 2
        || GetClientTeam(attacker) == GetClientTeam(victim)) return;
    char actualWeapon[64];
    event.GetString("weapon", actualWeapon, sizeof(actualWeapon));
    Sanitize(actualWeapon, sizeof(actualWeapon));
    if (!actualWeapon[0] || StrEqual(actualWeapon, "world") || StrEqual(actualWeapon, "worldspawn")) return;
    int penetrated = event.GetInt("penetrated", 0);
    if (g_HaveRoundStart) g_RoundOrdinal[attacker]++;

    if (!HasControl(attacker) || (g_Control[attacker].dead && !MatchesDelayedThrow(attacker, actualWeapon)))
    {
        // Metadata only. The overlay still requires a matching GSI kill.
        if (g_HaveRoundStart)
        {
            g_TargetCount[attacker]++;
            char target[MAX_NAME_LENGTH];
            if (GetClientName(victim, target, sizeof(target)))
            {
                Sanitize(target, sizeof(target));
                WriteEvidence(attacker, "kill", actualWeapon, event.GetBool("headshot"), target, penetrated);
            }
        }
        return;
    }

    g_Control[attacker].kills++;

    char attackerName[MAX_NAME_LENGTH], attackerAuth[64];
    char victimName[MAX_NAME_LENGTH], victimAuth[64];
    DescribeClient(attacker, attackerName, sizeof(attackerName), attackerAuth, sizeof(attackerAuth));
    DescribeClient(victim, victimName, sizeof(victimName), victimAuth, sizeof(victimAuth));
    Sanitize(attackerName, sizeof(attackerName));
    Sanitize(victimName, sizeof(victimName));

    int attackerTeam = GetClientTeam(attacker);
    int enemiesAliveAfter = CountEnemiesAliveAfter(attackerTeam, victim);

    // Some bot mods supply realistic Steam IDs. Keep the bot identity
    // separate; it is not proof that the controller owns that account.
    int bot = GetClientOfUserId(g_Control[attacker].botUid);
    bool botUnique = IsUsableClient(bot) && bot != attacker && GetClientTeam(bot) == attackerTeam
        && UniqueTeamName(bot, g_Control[attacker].botName);
    char line[1280];
    FormatEx(
        line,
        sizeof(line),
        "DEATH|controlled=1|controlled_bot_uid=%d|controlled_count=%d|enemies_alive_after=%d|attacker_uid=%d|attacker_client=%d|attacker_auth=%s|attacker_name=%s|attacker_bot=%d|victim_uid=%d|victim_client=%d|victim_auth=%s|victim_name=%s|weapon=%s|headshot=%d|attacker_team=%d|posthumous=%d|tick=%d|controlled_bot_auth=%s|controlled_bot_name=%s|attacker_unique=%d|bot_unique=%d|round_ordinal=%d",
        g_Control[attacker].botUid,
        g_Control[attacker].kills,
        enemiesAliveAfter,
        attackerUserId,
        attacker,
        attackerAuth,
        attackerName,
        IsUsableClient(attacker) && IsFakeClient(attacker),
        victimUserId,
        victim,
        victimAuth,
        victimName,
        actualWeapon,
        event.GetBool("headshot"),
        attackerTeam,
        g_Control[attacker].dead,
        GetGameTickCount(),
        g_Control[attacker].botAuth,
        g_Control[attacker].botName,
        UniqueTeamName(attacker, attackerName),
        botUnique,
        g_HaveRoundStart ? g_RoundOrdinal[attacker] : 0
    );
    WriteDeathEvidence(line, penetrated);
}

public void Event_BotTakeover(Event event, const char[] name, bool dontBroadcast)
{
    int playerUserId = event.GetInt("userid");
    int player = GetClientOfUserId(playerUserId);
    int botUserId = event.GetInt("botid");
    if (IsUsableClient(player))
    {
        ClearControlState(player);
        g_Control[player].ownerUid = playerUserId;
        g_Control[player].ownerSerial = GetClientSerial(player);
        g_Control[player].team = GetClientTeam(player);
        g_Control[player].botUid = botUserId;
        DescribeClient(GetClientOfUserId(botUserId), g_Control[player].botName, MAX_NAME_LENGTH,
            g_Control[player].botAuth, 64);
        Sanitize(g_Control[player].botName, MAX_NAME_LENGTH);
    }
    WriteControlEvent("BOT_TAKEOVER", playerUserId, botUserId, event.GetInt("index"));
}

int CountEnemiesAliveAfter(int attackerTeam, int victim)
{
    int count = 0;
    for (int client = 1; client <= MaxClients; client++)
    {
        if (client == victim || !IsUsableClient(client) || !IsPlayerAlive(client))
        {
            continue;
        }

        int team = GetClientTeam(client);
        if (team >= 2 && team != attackerTeam)
        {
            count++;
        }
    }
    return count;
}

void ClearAllControlState()
{
    for (int client = 1; client <= MaxClients; client++)
    {
        g_RoundOrdinal[client] = 0;
        ClearControlState(client);
    }
}

void ClearControlState(int client)
{
    if (client <= 0 || client > MaxClients)
    {
        return;
    }
    ControlState reset;
    g_Control[client] = reset;
}

void WriteControlEvent(const char[] kind, int playerUserId, int botUserId, int index)
{
    int player = GetClientOfUserId(playerUserId);
    int bot = GetClientOfUserId(botUserId);
    char playerName[MAX_NAME_LENGTH], playerAuth[64];
    char botName[MAX_NAME_LENGTH], botAuth[64];
    DescribeClient(player, playerName, sizeof(playerName), playerAuth, sizeof(playerAuth));
    DescribeClient(bot, botName, sizeof(botName), botAuth, sizeof(botAuth));
    Sanitize(playerName, sizeof(playerName));
    Sanitize(botName, sizeof(botName));

    char line[640];
    FormatEx(
        line,
        sizeof(line),
        "%s|player_uid=%d|player_client=%d|player_auth=%s|player_name=%s|bot_uid=%d|bot_client=%d|bot_auth=%s|bot_name=%s|index=%d",
        kind,
        playerUserId,
        player,
        playerAuth,
        playerName,
        botUserId,
        bot,
        botAuth,
        botName,
        index
    );
    WriteBridgeLine(line);
}

void DescribeClient(int client, char[] clientName, int nameLength, char[] auth, int authLength)
{
    strcopy(clientName, nameLength, "none");
    strcopy(auth, authLength, "none");
    if (!IsUsableClient(client))
    {
        return;
    }

    GetClientName(client, clientName, nameLength);
    if (!GetClientAuthId(client, AuthId_SteamID64, auth, authLength, false))
    {
        strcopy(auth, authLength, IsFakeClient(client) ? "BOT" : "unknown");
    }
}

bool IsUsableClient(int client)
{
    return client > 0 && client <= MaxClients && IsClientInGame(client);
}

void Sanitize(char[] value, int maxLength)
{
    ReplaceString(value, maxLength, "|", "/", false);
    ReplaceString(value, maxLength, "\r", " ", false);
    ReplaceString(value, maxLength, "\n", " ", false);
}

void WriteBridgeLine(const char[] line)
{
    LogToFileEx(g_LogPath, "%s", line);
}
