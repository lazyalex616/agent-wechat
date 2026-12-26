//! System notices that arrive as a type-10002 control and are stored as a
//! type-10000 row that keeps the control's XML: a pinned message
//! (`group_pin_notices`) and a worded template (`template_notices`), such as
//! a renamed group or a new member. The sentence is made on every read.
use wechat_protocol::wire::AddMessage;

/// The message type of a system notice, which the official client stores.
pub(crate) const STORED_TYPE: i32 = 10000;

/// The XML of a received system control. In a group it can follow a
/// "sender:\n" envelope, whose sender is a member or the group itself.
pub(crate) fn control_xml(message: &AddMessage) -> Option<&str> {
    if message.message_type != crate::pats::SYSTEM_CONTROL_TYPE {
        return None;
    }
    let text = std::str::from_utf8(&message.content).ok()?;
    if text.trim_start().starts_with('<') {
        return Some(text);
    }
    if !["@chatroom", "@im.chatroom"]
        .iter()
        .any(|group| message.peer.ends_with(group))
    {
        return None;
    }
    let (sender, xml) = text.split_once(":\n")?;
    (!sender.is_empty() && sender.len() <= 512).then_some(xml)
}

/// Whether a message is one of these notices in its stored form. They never
/// count as unread.
pub(crate) fn is_stored_notice(message_type: i32, body: &[u8]) -> bool {
    message_type == STORED_TYPE
        && std::str::from_utf8(body).is_ok_and(|text| {
            crate::group_pin_notices::is_notice(text) || crate::template_notices::is_notice(text)
        })
}

/// The sentence of a system notice stored as XML or with links in its text.
pub(crate) fn stored_notice(content: &str, own: Option<&str>) -> Option<String> {
    crate::payments::stored_notice(content)
        .or_else(|| crate::group_pin_notices::stored_notice(content, own))
        .or_else(|| crate::template_notices::stored_notice(content))
        .or_else(|| linked_notice(content))
}

/// The text of a plain notice with web links, such as "Your account has been
/// restricted ... Tap <a href="https://...">Learn More</a>." A link into the
/// app, such as the one to edit a recalled message, does nothing here, and
/// any other tag means the content isn't a sentence.
fn linked_notice(content: &str) -> Option<String> {
    let mut tags = content.split('<').skip(1).peekable();
    tags.peek()?;
    let only_links = tags.all(|tag| {
        let tag = tag.to_ascii_lowercase();
        tag.starts_with("/a>")
            || ["a href=\"https://", "a href=\"http://"]
                .iter()
                .any(|link| tag.starts_with(link))
    });
    only_links
        .then(|| crate::payments::notice_text(content))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::stored_notice;

    #[test]
    fn a_plain_notice_with_a_link_keeps_its_text() {
        // The wording WeChat sends to an account restricted in a group; the
        // link is shortened.
        let restricted = "Your account has been restricted from chatting in this group. \
            Tap <a href=\"https://security.wechat.com/security/acct/x?t=unban/index&scene_type=0\">\
            Learn More</a>.";
        assert_eq!(
            stored_notice(restricted, None).as_deref(),
            Some("Your account has been restricted from chatting in this group. Tap Learn More.")
        );
        for other in [
            "no link",
            "You recalled a message <a href=\"weixin://revoke_edit\">Edit</a>",
            "<sysmsg type=\"x\"><a href=\"https://y\">z</a></sysmsg>",
            "text <img src=\"x\"/> <a href=\"https://y\">z</a>",
            "text <a href=\"https://y\"",
            "<a href=\"https://y\"></a>",
        ] {
            assert_eq!(stored_notice(other, None), None, "{other}");
        }
    }
}
